import AVFoundation
import CoreAudio
import Foundation
import Speech

// Glide's voice and the chat's dictation on macOS. Nothing here starts another
// program. Glide's speech never leaves the Mac.

@_silgen_name("vouy_objc_try")
private func vouy_objc_try(
    _ fn: @convention(c) (UnsafeMutableRawPointer?) -> Void,
    _ ctx: UnsafeMutableRawPointer?,
    _ errBuf: UnsafeMutablePointer<CChar>?,
    _ errCap: Int
) -> Int32

private final class ObjCTryBox {
    let body: () -> Void
    init(_ body: @escaping () -> Void) { self.body = body }
}

/// Audio calls can raise Objective-C exceptions, which Swift cannot catch.
private func objcTry(_ body: () -> Void) -> String? {
    var err: String? = nil
    withoutActuallyEscaping(body) { escapingBody in
        let box = ObjCTryBox(escapingBody)
        withExtendedLifetime(box) {
            let raw = Unmanaged.passUnretained(box).toOpaque()
            var buf = [CChar](repeating: 0, count: 256)
            let ok = vouy_objc_try({ ctx in
                guard let ctx = ctx else { return }
                let b = Unmanaged<ObjCTryBox>.fromOpaque(ctx).takeUnretainedValue()
                b.body()
            }, raw, &buf, buf.count)
            if ok == 0 {
                let msg = String(cString: buf).trimmingCharacters(in: .whitespacesAndNewlines)
                err = msg.isEmpty ? "Audio device error." : msg
            }
        }
    }
    return err
}

private func hasAudioInputDevice() -> Bool {
    guard AVCaptureDevice.default(for: .audio) != nil else { return false }

    var deviceId = AudioDeviceID(kAudioObjectUnknown)
    var propSize = UInt32(MemoryLayout<AudioDeviceID>.size)
    var defaultAddr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDefaultInputDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    let status = AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject),
        &defaultAddr,
        0,
        nil,
        &propSize,
        &deviceId
    )
    if status != noErr || deviceId == AudioDeviceID(kAudioObjectUnknown) {
        return false
    }

    var streamAddr = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyStreamConfiguration,
        mScope: kAudioDevicePropertyScopeInput,
        mElement: kAudioObjectPropertyElementMain
    )
    var dataSize: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(deviceId, &streamAddr, 0, nil, &dataSize) == noErr,
          dataSize >= UInt32(MemoryLayout<AudioBufferList>.size) else {
        return false
    }

    let rawPtr = UnsafeMutableRawPointer.allocate(
        byteCount: Int(dataSize),
        alignment: MemoryLayout<AudioBufferList>.alignment
    )
    defer { rawPtr.deallocate() }
    let listPtr = rawPtr.assumingMemoryBound(to: AudioBufferList.self)
    guard AudioObjectGetPropertyData(deviceId, &streamAddr, 0, nil, &dataSize, listPtr) == noErr else {
        return false
    }
    let buffers = UnsafeMutableAudioBufferListPointer(listPtr)
    var channels: UInt32 = 0
    for buf in buffers {
        channels += buf.mNumberChannels
    }
    return channels > 0
}

/// Turns what a person said so far into text.
protocol VoiceEar: AnyObject {
    func feed(_ buffer: AVAudioPCMBuffer)
    /// Ends this utterance. `done` gets its text and the next one starts empty.
    func flush(_ done: @escaping (String) -> Void)
    func stop()
}

func voiceJoin(_ a: String, _ b: String) -> String {
    let ta = a.trimmingCharacters(in: .whitespacesAndNewlines)
    let tb = b.trimmingCharacters(in: .whitespacesAndNewlines)
    if ta.isEmpty { return tb }
    if tb.isEmpty { return ta }
    // Chinese and Japanese put no space between sentences.
    if let s = tb.unicodeScalars.first?.value, s >= 0x2E80, !(0xAC00...0xD7AF).contains(s) { return ta + tb }
    return ta + " " + tb
}

/// macOS 26 and later: SpeechAnalyzer, always on the device.
@available(macOS 26.0, *)
final class AnalyzerEar: VoiceEar {
    private let lock = NSLock()
    private let analyzer: SpeechAnalyzer
    private let format: AVAudioFormat
    private let input: AsyncStream<AnalyzerInput>.Continuation
    private var converter: AVAudioConverter?
    private var parts: [(range: CMTimeRange, text: String, final: Bool)] = []
    /// Audio before this belongs to an utterance that is already answered.
    private var from = CMTime.zero
    private var tasks: [Task<Void, Never>] = []
    private var stopped = false
    private let onText: (String) -> Void
    private let onFail: (String) -> Void

    /// The recogniser for a language. The one for dictation comes first: with
    /// short commands its words arrive sooner, and SpeechTranscriber often
    /// spoils the text when an utterance is closed in the middle of a stream.
    static func module(_ language: String) async -> (any SpeechModule)? {
        let all = await modules(language)
        for m in all where await installed(m) { return m }
        return all.first
    }

    private static func modules(_ language: String) async -> [any SpeechModule] {
        let want = Locale(identifier: language)
        var all: [any SpeechModule] = []
        if let l = await DictationTranscriber.supportedLocale(equivalentTo: want) {
            all.append(DictationTranscriber(locale: l, contentHints: [], transcriptionOptions: [.punctuation], reportingOptions: [.volatileResults, .frequentFinalization], attributeOptions: []))
        }
        if SpeechTranscriber.isAvailable, let l = await SpeechTranscriber.supportedLocale(equivalentTo: want) {
            all.append(SpeechTranscriber(locale: l, transcriptionOptions: [], reportingOptions: [.volatileResults, .fastResults], attributeOptions: []))
        }
        return all
    }

    static func installed(_ module: any SpeechModule) async -> Bool {
        if await AssetInventory.status(forModules: [module]) == .installed { return true }
        // Another app may have brought it. Then it only needs to be claimed.
        let mine: [Locale], here: [Locale]
        if let m = module as? SpeechTranscriber {
            (mine, here) = (m.selectedLocales, await SpeechTranscriber.installedLocales)
        } else if let m = module as? DictationTranscriber {
            (mine, here) = (m.selectedLocales, await DictationTranscriber.installedLocales)
        } else {
            return false
        }
        let names = Set(here.map { $0.identifier(.bcp47) })
        guard let l = mine.first, names.contains(l.identifier(.bcp47)) else { return false }
        _ = try? await AssetInventory.reserve(locale: l)
        return await AssetInventory.status(forModules: [module]) == .installed
    }

    init?(_ module: any SpeechModule, onText: @escaping (String) -> Void, onFail: @escaping (String) -> Void) async {
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]) else { return nil }
        self.format = format
        self.onText = onText
        self.onFail = onFail
        analyzer = SpeechAnalyzer(modules: [module], options: .init(priority: .userInitiated, modelRetention: .processLifetime))
        let (stream, input) = AsyncStream<AnalyzerInput>.makeStream()
        self.input = input
        let context = AnalysisContext()
        context.contextualStrings[.general] = voiceNames
        try? await analyzer.setContext(context)
        do {
            try await analyzer.prepareToAnalyze(in: format)
            try await analyzer.start(inputSequence: stream)
        } catch {
            return nil
        }
        let read = Task { [weak self] in
            do {
                if let t = module as? SpeechTranscriber {
                    for try await r in t.results { self?.heard(String(r.text.characters), r.range, r.isFinal) }
                } else if let t = module as? DictationTranscriber {
                    for try await r in t.results { self?.heard(String(r.text.characters), r.range, r.isFinal) }
                }
            } catch {
                self?.failed(error)
            }
        }
        lock.withLock { tasks.append(read) }
    }

    private func failed(_ error: Error) {
        if lock.withLock({ stopped }) || error is CancellationError { return }
        onFail(error.localizedDescription)
    }

    private var whole: String { parts.reduce("") { voiceJoin($0, $1.text) } }

    private func heard(_ text: String, _ range: CMTimeRange, _ final: Bool) {
        let all: String? = lock.withLock {
            if stopped || range.end <= from { return nil }
            // A newer result takes the place of all it overlaps.
            parts.removeAll { !$0.final && $0.range.end > range.start && $0.range.start < range.end }
            let at = parts.firstIndex { $0.range.start >= range.end } ?? parts.count
            parts.insert((range, text, final), at: at)
            return whole
        }
        if let all { onText(all) }
    }

    func feed(_ buffer: AVAudioPCMBuffer) {
        if buffer.format == format {
            input.yield(AnalyzerInput(buffer: buffer))
            return
        }
        if converter?.inputFormat != buffer.format {
            converter = AVAudioConverter(from: buffer.format, to: format)
            converter?.primeMethod = .none
        }
        guard let converter, let out = voiceConvert(buffer, converter) else { return }
        input.yield(AnalyzerInput(buffer: out))
    }

    func flush(_ done: @escaping (String) -> Void) {
        Task { [weak self] in
            guard let self else { return }
            try? await self.analyzer.finalize(through: nil)
            // The last result can arrive just after finalize returns.
            for _ in 0..<12 where self.lock.withLock({ self.parts.contains { !$0.final } }) {
                try? await Task.sleep(nanoseconds: 10_000_000)
            }
            let text: String = self.lock.withLock {
                let t = self.whole
                self.from = self.parts.last?.range.end ?? self.from
                self.parts = []
                return t
            }
            done(text)
        }
    }

    func stop() {
        let old: [Task<Void, Never>] = lock.withLock {
            stopped = true
            defer { tasks = [] }
            return tasks
        }
        input.finish()
        let analyzer = self.analyzer
        Task {
            await analyzer.cancelAndFinishNow()
            old.forEach { $0.cancel() }
        }
    }
}

/// Before macOS 26, and while Apple's newer model is not on this Mac.
final class ClassicEar: VoiceEar {
    private final class Take {
        let request = SFSpeechAudioBufferRecognitionRequest()
        var task: SFSpeechRecognitionTask?
        var before = ""
        var last = ""
        var done: ((String) -> Void)?
        var text: String { voiceJoin(before, last) }
    }

    private let lock = NSRecursiveLock()
    private let recognizer: SFSpeechRecognizer
    private let onDevice: Bool
    private var take: Take?
    private var stopped = false
    private let onText: (String) -> Void
    private let onFail: (String) -> Void
    /// Silence, a restart or a cancelled task. Not worth telling anyone.
    private static let transient: Set<Int> = [1110, 216, 203, 209, 301]

    init(_ recognizer: SFSpeechRecognizer, onDevice: Bool, onText: @escaping (String) -> Void, onFail: @escaping (String) -> Void) {
        self.recognizer = recognizer
        self.onDevice = onDevice
        self.onText = onText
        self.onFail = onFail
        lock.withLock { begin("") }
    }

    private func begin(_ before: String) {
        let t = Take()
        t.before = before
        t.request.requiresOnDeviceRecognition = onDevice
        t.request.shouldReportPartialResults = true
        t.request.taskHint = .dictation
        t.request.contextualStrings = voiceNames
        if #available(macOS 13.0, *) { t.request.addsPunctuation = true }
        take = t
        t.task = recognizer.recognitionTask(with: t.request) { [weak self, weak t] result, error in
            guard let self, let t else { return }
            self.heard(t, result, error)
        }
    }

    private func heard(_ t: Take, _ result: SFSpeechRecognitionResult?, _ error: Error?) {
        var tell: (() -> Void)?
        lock.lock()
        if !stopped {
            if let text = result?.bestTranscription.formattedString.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
                // After a pause the recogniser starts over. Keep what it had.
                if text.count < t.last.count, !Self.continues(t.last, text) { t.before = t.text }
                t.last = text
                let all = t.text
                if t === take { tell = { self.onText(all) } }
            }
            if result?.isFinal == true || error != nil {
                if let done = t.done {
                    t.done = nil
                    let all = t.text
                    tell = { done(all) }
                } else if t === take {
                    if let e = error as NSError?, !Self.transient.contains(e.code) {
                        stopped = true
                        take = nil
                        tell = { self.onFail(e.localizedDescription) }
                    } else {
                        begin(t.text)
                    }
                }
            }
        }
        lock.unlock()
        tell?()
    }

    private static func continues(_ old: String, _ new: String) -> Bool {
        let o = old.lowercased(), n = new.lowercased()
        if n.count >= 4, o.hasPrefix(n) { return true }
        return zip(o, n).prefix { $0 == $1 }.count >= min(6, max(3, o.count / 2))
    }

    func feed(_ buffer: AVAudioPCMBuffer) {
        lock.withLock { take?.request.append(buffer) }
    }

    func flush(_ done: @escaping (String) -> Void) {
        lock.lock()
        guard let t = take, !stopped else {
            lock.unlock()
            done("")
            return
        }
        t.done = done
        begin("")
        t.request.endAudio()
        lock.unlock()
        // It can stay silent when it heard nothing.
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.6) { [self] in
            lock.lock()
            let late = t.done
            t.done = nil
            let all = t.text
            lock.unlock()
            if let late {
                t.task?.cancel()
                late(all)
            }
        }
    }

    func stop() {
        lock.withLock {
            stopped = true
            take?.request.endAudio()
            take?.task?.cancel()
            take = nil
        }
    }
}

private let voiceNames = ["Vouy", "Glide", "GitHub", "Xcode", "SwiftUI", "TypeScript", "macOS", "Codex"]

func voiceConvert(_ buffer: AVAudioPCMBuffer, _ converter: AVAudioConverter) -> AVAudioPCMBuffer? {
    let ratio = converter.outputFormat.sampleRate / converter.inputFormat.sampleRate
    let room = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 64
    guard let out = AVAudioPCMBuffer(pcmFormat: converter.outputFormat, frameCapacity: room) else { return nil }
    var given = false
    var error: NSError?
    converter.convert(to: out, error: &error) { _, status in
        if given {
            status.pointee = .noDataNow
            return nil
        }
        given = true
        status.pointee = .haveData
        return buffer
    }
    return error == nil && out.frameLength > 0 ? out : nil
}

/// The best installed voice of a language: premium, enhanced, then default.
func voicePick(_ language: String) -> AVSpeechSynthesisVoice? {
    let base = language.split(separator: "-").first.map(String.init) ?? language
    func rank(_ v: AVSpeechSynthesisVoice) -> Int? {
        guard v.language == language || v.language.hasPrefix(base + "-") else { return nil }
        // Joke voices, and the old robots that sound as bad.
        if #available(macOS 14.0, *), v.voiceTraits.contains(.isNoveltyVoice) || v.voiceTraits.contains(.isPersonalVoice) { return nil }
        if v.identifier.contains("speech.synthesis.voice") { return nil }
        var r = 0
        if #available(macOS 13.0, *), v.quality == .premium { r = 200 } else if v.quality == .enhanced { r = 100 }
        if v.language == language { r += 50 }
        if v.identifier.contains("eloquence") { r -= 40 }
        if v.identifier.contains("super-compact") { r -= 10 }
        if v.identifier == AVSpeechSynthesisVoice(language: language)?.identifier { r += 5 }
        return r
    }
    return AVSpeechSynthesisVoice.speechVoices()
        .compactMap { v in rank(v).map { (v, $0) } }
        .max { $0.1 < $1.1 }?.0 ?? AVSpeechSynthesisVoice(language: language)
}

private let voiceSink = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1)!

/// Speaks sentences one after the other into an audio node, so the system's
/// echo canceller knows exactly what is playing and a stop is immediate.
final class VoiceMouth: NSObject, AVSpeechSynthesizerDelegate, @unchecked Sendable {
    private let queue = DispatchQueue(label: "vouy.voice.mouth", qos: .userInteractive)
    private let synth = AVSpeechSynthesizer()
    private var waiting: [(text: String, turn: UInt64)] = []
    private var turn: UInt64 = 0
    private var piece: UInt64 = 0
    private var busy = false
    private var now: AVSpeechUtterance?
    private var converter: AVAudioConverter?
    private var cachedLang = ""
    private var cachedVoice: AVSpeechSynthesisVoice?
    var language = "en-US"
    /// Plays a buffer and calls back once it was heard.
    var play: (AVAudioPCMBuffer, (() -> Void)?) -> Void = { _, done in done?() }
    var silence: () -> Void = {}
    var spoken: (UInt64) -> Void = { _ in }

    override init() {
        super.init()
        synth.delegate = self
    }

    func say(_ text: String, _ turn: UInt64) {
        queue.async {
            self.turn = turn
            self.waiting.append((text, turn))
            self.next()
        }
    }

    func hush() {
        queue.async {
            self.waiting = []
            self.piece &+= 1
            self.busy = false
            self.now = nil
            self.synth.stopSpeaking(at: .immediate)
            self.silence()
        }
    }

    private func next() {
        guard !busy, !waiting.isEmpty else { return }
        let (text, turn) = waiting.removeFirst()
        busy = true
        piece &+= 1
        let mine = piece
        let u = AVSpeechUtterance(string: text)
        if cachedLang != language {
            cachedLang = language
            cachedVoice = voicePick(language)
        }
        u.voice = cachedVoice
        u.rate = AVSpeechUtteranceDefaultSpeechRate * 1.18
        u.preUtteranceDelay = 0
        u.postUtteranceDelay = 0
        converter = nil
        now = u
        synth.write(u) { [weak self] buffer in
            guard let self, let pcm = buffer as? AVAudioPCMBuffer else { return }
            self.queue.async { self.got(pcm, mine, turn) }
        }
    }

    private func got(_ pcm: AVAudioPCMBuffer, _ mine: UInt64, _ turn: UInt64) {
        guard mine == piece else { return }
        if pcm.frameLength == 0 {
            end(mine, turn)
            return
        }
        if converter?.inputFormat != pcm.format { converter = AVAudioConverter(from: pcm.format, to: voiceSink) }
        guard let converter, let out = voiceConvert(pcm, converter) else { return }
        play(out, nil)
    }

    /// A tiny breath closes the sentence and tells when it was heard.
    private func end(_ mine: UInt64, _ turn: UInt64) {
        guard mine == piece, busy else { return }
        busy = false
        now = nil
        piece &+= 1
        if let gap = AVAudioPCMBuffer(pcmFormat: voiceSink, frameCapacity: 960) {
            gap.frameLength = 960
            memset(gap.floatChannelData![0], 0, 960 * 4)
            play(gap) { self.spoken(turn) }
        } else {
            spoken(turn)
        }
        next()
    }

    func speechSynthesizer(_ s: AVSpeechSynthesizer, didFinish u: AVSpeechUtterance) {
        // Some voices never send the empty buffer that marks the end.
        queue.asyncAfter(deadline: .now() + 0.04) {
            if self.now === u { self.end(self.piece, self.turn) }
        }
    }
}

private typealias VoiceEvent = @convention(c) (Int32, UInt64, Float, UnsafePointer<CChar>?) -> Void

/// The microphone, the recogniser and the loudspeaker.
private final class GlideVoiceHost {
    static let shared = GlideVoiceHost()
    private enum Kind: Int32 { case sound = 0, partial, flushed, ready, failed, spoken }

    private let queue = DispatchQueue(label: "vouy.voice", qos: .userInteractive)
    private let lock = NSLock()
    private let mouth = VoiceMouth()

    // Guarded by `lock`.
    private var onEvent: VoiceEvent?
    private var epoch: UInt64 = 0
    private var live = false
    private var echoFree = false
    private var muted = false
    private var listening = false
    private var pending = 0
    private var failure: String?
    private var level: Float = 0
    private var text = ""
    private var lastMs: Int64 = 0
    private var ear: VoiceEar?
    private var early: [AVAudioPCMBuffer] = []

    // Used on `queue` only.
    private var engine: AVAudioEngine?
    private var player: AVAudioPlayerNode?
    private var aloneEngine: AVAudioEngine?
    private var alonePlayer: AVAudioPlayerNode?
    private var observer: NSObjectProtocol?
    private var restarts = 0

    init() {
        mouth.play = { [weak self] buffer, done in
            guard let self else { return }
            self.queue.async { self.play(buffer, done) }
        }
        mouth.silence = { [weak self] in
            guard let self else { return }
            self.queue.async {
                _ = objcTry { self.player?.stop(); self.alonePlayer?.stop() }
            }
        }
        mouth.spoken = { [weak self] turn in
            guard let self else { return }
            self.lock.withLock { self.pending = max(0, self.pending - 1) }
            self.send(.spoken, turn, 0, nil)
        }
    }

    private func send(_ kind: Kind, _ id: UInt64, _ value: Float, _ text: String?) {
        guard let f = lock.withLock({ onEvent }) else { return }
        if let text { text.withCString { f(kind.rawValue, id, value, $0) } } else { f(kind.rawValue, id, value, nil) }
    }

    private func current(_ e: UInt64) -> Bool { lock.withLock { epoch == e } }

    func setEvents(_ f: VoiceEvent?) { lock.withLock { onEvent = f } }

    /// `live` is Glide: echo cancelled, and never sent to a server. Otherwise
    /// it is dictation, where macOS decides for languages it has no model for.
    func start(_ language: String, live: Bool, epoch wanted: UInt64?) {
        let e: UInt64 = lock.withLock {
            epoch = wanted ?? (epoch &+ 1)
            self.live = live
            listening = false
            failure = nil
            muted = false
            text = ""
            lastMs = 0
            early = []
            return epoch
        }
        mouth.language = language
        SFSpeechRecognizer.requestAuthorization { status in
            guard self.current(e) else { return }
            if status != .authorized {
                self.fail(e, "Enable Speech Recognition for Vouy in System Settings.")
                return
            }
            AVCaptureDevice.requestAccess(for: .audio) { granted in
                guard self.current(e) else { return }
                if !granted {
                    self.fail(e, "Enable Microphone for Vouy in System Settings.")
                    return
                }
                // The microphone opens at once. What is said while the
                // recogniser loads is kept and given to it.
                self.queue.async {
                    guard self.current(e) else { return }
                    self.restarts = 0
                    if let problem = self.openMic(live, e) { self.fail(e, problem) }
                }
                Task { await self.openEar(language, live, e) }
            }
        }
    }

    private func fail(_ e: UInt64, _ message: String) {
        let ours: Bool = lock.withLock {
            if epoch != e { return false }
            listening = false
            failure = message
            level = 0
            return true
        }
        if !ours { return }
        queue.async { self.closeMic() }
        dropEar()
        send(.failed, e, 0, message)
    }

    private func dropEar() {
        let old: VoiceEar? = lock.withLock {
            defer { ear = nil; early = [] }
            return ear
        }
        old?.stop()
    }

    private func openEar(_ language: String, _ live: Bool, _ e: UInt64) async {
        dropEar()
        let onText: (String) -> Void = { [weak self] t in
            guard let self else { return }
            let ours: Bool = self.lock.withLock {
                if self.epoch != e { return false }
                if self.text != t {
                    self.text = t
                    self.lastMs = Int64(Date().timeIntervalSince1970 * 1000)
                }
                return true
            }
            if ours { self.send(.partial, e, 0, t) }
        }
        let onFail: (String) -> Void = { [weak self] in self?.fail(e, $0) }
        var made: VoiceEar?
        if #available(macOS 26.0, *), let module = await AnalyzerEar.module(language), await AnalyzerEar.installed(module) {
            made = await AnalyzerEar(module, onText: onText, onFail: onFail)
        }
        if made == nil, let r = SFSpeechRecognizer(locale: Locale(identifier: language)), r.isAvailable {
            if r.supportsOnDeviceRecognition || !live {
                made = ClassicEar(r, onDevice: r.supportsOnDeviceRecognition, onText: onText, onFail: onFail)
            }
        }
        guard let made else {
            fail(e, "This Mac has no on-device speech model for this language yet.")
            return
        }
        let kept: [AVAudioPCMBuffer]? = lock.withLock {
            if epoch != e { return nil }
            defer { early = [] }
            ear = made
            return early
        }
        guard let kept else {
            made.stop()
            return
        }
        kept.forEach(made.feed)
    }

    private func openMic(_ live: Bool, _ e: UInt64) -> String? {
        closeMic()
        if !hasAudioInputDevice() { return "No microphone connected." }
        if live {
            let first = tryOpenMic(useVoiceProcessing: true, e: e)
            if first != "" { return first }
        }
        return tryOpenMic(useVoiceProcessing: false, e: e)
    }

    /// Returns `nil` on success, `""` if caller should retry without voice processing,
    /// or a user-facing error message when the device itself is missing.
    private func tryOpenMic(useVoiceProcessing: Bool, e: UInt64) -> String? {
        let engine = AVAudioEngine()
        let player = AVAudioPlayerNode()
        var cancelled = false
        var bad = false
        if objcTry({
            let mic = engine.inputNode
            if useVoiceProcessing {
                // Apple's voice processing removes what this Mac plays, but fails on
                // some output/input combinations, so callers fall back without it.
                do {
                    try mic.setVoiceProcessingEnabled(true)
                    cancelled = true
                } catch {}
                if cancelled, #available(macOS 14.0, *) {
                    mic.voiceProcessingOtherAudioDuckingConfiguration = .init(enableAdvancedDucking: false, duckingLevel: .min)
                }
            }
            engine.attach(player)
            engine.connect(player, to: engine.mainMixerNode, format: voiceSink)
            let format = mic.outputFormat(forBus: 0)
            if format.sampleRate <= 0 || format.channelCount == 0 {
                bad = true
                return
            }
            mic.installTap(onBus: 0, bufferSize: AVAudioFrameCount(max(512, format.sampleRate * 0.02)), format: nil) { [weak self] buffer, _ in
                self?.heard(buffer, e)
            }
            engine.prepare()
        }) != nil {
            _ = objcTry { engine.stop() }
            return useVoiceProcessing ? "" : "Could not start the microphone."
        }
        if bad { return "No microphone connected." }
        do {
            try engine.start()
        } catch {
            _ = objcTry {
                engine.inputNode.removeTap(onBus: 0)
                engine.stop()
            }
            return useVoiceProcessing ? "" : "Could not start the microphone."
        }
        self.engine = engine
        self.player = player
        observer = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil) { [weak self] _ in
            self?.queue.asyncAfter(deadline: .now() + 0.2) { self?.changed(e) }
        }
        lock.withLock { if epoch == e { listening = true; echoFree = cancelled } }
        send(.ready, e, cancelled ? 1 : 0, nil)
        return nil
    }

    /// Headphones came or went. Open the new device instead of giving up.
    private func changed(_ e: UInt64) {
        guard current(e), let engine, !engine.isRunning else { return }
        restarts += 1
        let live = lock.withLock { self.live }
        if restarts > 5 {
            fail(e, "Microphone disconnected.")
        } else if let problem = openMic(live, e) {
            fail(e, problem)
        }
    }

    private func closeMic() {
        if let observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
        if let engine {
            _ = objcTry {
                self.player?.stop()
                engine.inputNode.removeTap(onBus: 0)
                engine.stop()
            }
        }
        engine = nil
        player = nil
    }

    private func heard(_ buffer: AVAudioPCMBuffer, _ e: UInt64) {
        let n = Int(buffer.frameLength)
        guard n > 0, let from = buffer.floatChannelData?[0],
              let mono = AVAudioFormat(standardFormatWithSampleRate: buffer.format.sampleRate, channels: 1),
              let copy = AVAudioPCMBuffer(pcmFormat: mono, frameCapacity: buffer.frameLength) else { return }
        // Voice processing can give several channels. The first is the voice.
        copy.frameLength = buffer.frameLength
        let to = copy.floatChannelData![0]
        let step = buffer.format.isInterleaved ? Int(buffer.format.channelCount) : 1
        var sum: Float = 0
        for i in 0..<n {
            let s = from[i * step]
            to[i] = s
            sum += s * s
        }
        let rms = sqrt(sum / Float(n))
        var send = false
        let ear: VoiceEar? = lock.withLock {
            if epoch != e { return nil }
            // Without an echo canceller it must not listen to Vouy.
            if muted || (!echoFree && pending > 0) {
                level = 0
                return nil
            }
            send = live
            level = level * 0.62 + min(1, rms * 11) * 0.38
            if self.ear == nil {
                early.append(copy)
                if early.count > 250 { early.removeFirst() }
            }
            return self.ear
        }
        ear?.feed(copy)
        if send { self.send(.sound, e, rms, nil) }
    }

    private func play(_ buffer: AVAudioPCMBuffer, _ done: (() -> Void)?) {
        if engine == nil || player == nil, alonePlayer == nil || aloneEngine?.isRunning != true {
            // Nobody is listening, so the microphone stays off.
            let e = AVAudioEngine(), p = AVAudioPlayerNode()
            var ok = false
            _ = objcTry {
                e.attach(p)
                e.connect(p, to: e.mainMixerNode, format: voiceSink)
                e.prepare()
                do { try e.start(); ok = true } catch {}
            }
            if !ok {
                done?()
                return
            }
            aloneEngine = e
            alonePlayer = p
        }
        guard let p = player ?? alonePlayer else {
            done?()
            return
        }
        if objcTry({
            if let done {
                p.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { _ in done() }
            } else {
                p.scheduleBuffer(buffer, completionHandler: nil)
            }
            if !p.isPlaying { p.play() }
        }) != nil {
            done?()
        }
    }

    func stop() {
        lock.withLock {
            epoch &+= 1
            listening = false
            level = 0
        }
        dropEar()
        queue.async { self.closeMic() }
    }

    func flush(_ id: UInt64) {
        let ear = lock.withLock { self.ear }
        guard let ear else {
            send(.flushed, id, 0, "")
            return
        }
        ear.flush { self.send(.flushed, id, 0, $0) }
    }

    func mute(_ on: Bool) { lock.withLock { muted = on } }

    func clear() {
        let ear: VoiceEar? = lock.withLock {
            text = ""
            lastMs = 0
            return self.ear
        }
        ear?.flush { [weak self] _ in self?.lock.withLock { self?.text = ""; self?.lastMs = 0 } }
    }

    func say(_ text: String, _ turn: UInt64) {
        lock.withLock { pending += 1 }
        mouth.say(text, turn)
    }

    func speakLanguage(_ language: String) { mouth.language = language }

    func hush() {
        lock.withLock { pending = 0 }
        mouth.hush()
        queue.async {
            self.aloneEngine?.stop()
            self.aloneEngine = nil
            self.alonePlayer = nil
        }
    }

    func poll(_ flags: UnsafeMutablePointer<Int32>?, _ levelOut: UnsafeMutablePointer<Float>?, _ msOut: UnsafeMutablePointer<Int64>?, _ buf: UnsafeMutablePointer<CChar>?, _ cap: Int) -> Int {
        let out: String = lock.withLock {
            flags?.pointee = (listening ? 1 : 0) | (pending > 0 ? 2 : 0) | (failure != nil ? 4 : 0)
            levelOut?.pointee = level
            msOut?.pointee = lastMs
            return failure ?? text
        }
        guard let buf, cap > 0 else { return 0 }
        let bytes = Array(out.utf8)
        var n = min(bytes.count, cap - 1)
        while n > 0 && n < bytes.count && bytes[n] & 0xc0 == 0x80 { n -= 1 }
        bytes.withUnsafeBytes { if n > 0 { memcpy(buf, $0.baseAddress!, n) } }
        buf[n] = 0
        return n
    }
}

private func voiceLocale(_ p: UnsafePointer<CChar>?) -> String {
    let code = p.map { String(cString: $0) } ?? "en"
    let locales = ["en": "en-US", "zh": "zh-CN", "ja": "ja-JP", "ko": "ko-KR", "ar": "ar-SA", "es": "es-ES", "fr": "fr-FR", "de": "de-DE", "it": "it-IT", "tr": "tr-TR", "ru": "ru-RU", "hi": "hi-IN", "fa": "fa-IR", "nl": "nl-NL", "pl": "pl-PL", "uk": "uk-UA", "id": "id-ID", "vi": "vi-VN", "sv": "sv-SE", "ro": "ro-RO"]
    return locales[code] ?? code
}

// The chat's dictation.

@_cdecl("vouy_voice_start")
public func vouyVoiceStart(_ language: UnsafePointer<CChar>?) -> Int32 {
    GlideVoiceHost.shared.start(voiceLocale(language), live: false, epoch: nil)
    return 1
}

@_cdecl("vouy_voice_stop")
public func vouyVoiceStop() { GlideVoiceHost.shared.stop() }

@_cdecl("vouy_voice_clear_transcript")
public func vouyVoiceClearTranscript() { GlideVoiceHost.shared.clear() }

@_cdecl("vouy_voice_speak")
public func vouyVoiceSpeak(_ text: UnsafePointer<CChar>?) {
    guard let text else { return }
    GlideVoiceHost.shared.hush()
    GlideVoiceHost.shared.say(String(cString: text), 0)
}

@_cdecl("vouy_voice_stop_speaking")
public func vouyVoiceStopSpeaking() { GlideVoiceHost.shared.hush() }

@_cdecl("vouy_voice_state")
public func vouyVoiceState(_ flags: UnsafeMutablePointer<Int32>?, _ level: UnsafeMutablePointer<Float>?, _ lastMs: UnsafeMutablePointer<Int64>?, _ buf: UnsafeMutablePointer<CChar>?, _ cap: Int) -> Int {
    GlideVoiceHost.shared.poll(flags, level, lastMs, buf, cap)
}

// Glide, through voice.rs.

@_cdecl("vouy_voice_live_events")
public func vouyVoiceLiveEvents(_ f: (@convention(c) (Int32, UInt64, Float, UnsafePointer<CChar>?) -> Void)?) {
    GlideVoiceHost.shared.setEvents(f)
}

@_cdecl("vouy_voice_live_start")
public func vouyVoiceLiveStart(_ language: UnsafePointer<CChar>?, _ epoch: UInt64) {
    GlideVoiceHost.shared.start(voiceLocale(language), live: true, epoch: epoch)
}

@_cdecl("vouy_voice_live_mute")
public func vouyVoiceLiveMute(_ on: Int32) { GlideVoiceHost.shared.mute(on != 0) }

@_cdecl("vouy_voice_live_flush")
public func vouyVoiceLiveFlush(_ id: UInt64) { GlideVoiceHost.shared.flush(id) }

@_cdecl("vouy_voice_live_say")
public func vouyVoiceLiveSay(_ language: UnsafePointer<CChar>?, _ text: UnsafePointer<CChar>?, _ turn: UInt64) {
    guard let text else { return }
    GlideVoiceHost.shared.speakLanguage(voiceLocale(language))
    GlideVoiceHost.shared.say(String(cString: text), turn)
}

/// 0: ready. 1: Apple's speech model for this language is not on this Mac.
/// 2: this Mac has no model for it at all.
@_cdecl("vouy_voice_live_model")
public func vouyVoiceLiveModel(_ language: UnsafePointer<CChar>?, _ done: @escaping @convention(c) (Int32) -> Void) {
    let language = voiceLocale(language)
    Task {
        if #available(macOS 26.0, *), let m = await AnalyzerEar.module(language) {
            if await AnalyzerEar.installed(m) { return done(0) }
            if SFSpeechRecognizer(locale: Locale(identifier: language))?.supportsOnDeviceRecognition == true { return done(0) }
            return done(1)
        }
        done(SFSpeechRecognizer(locale: Locale(identifier: language))?.supportsOnDeviceRecognition == true ? 0 : 2)
    }
}

/// Asks macOS to fetch its own speech model. Only after a press on Install.
@_cdecl("vouy_voice_live_install")
public func vouyVoiceLiveInstall(_ language: UnsafePointer<CChar>?, _ done: @escaping @convention(c) (Int32) -> Void) {
    let language = voiceLocale(language)
    Task {
        guard #available(macOS 26.0, *), let m = await AnalyzerEar.module(language) else { return done(0) }
        do {
            try await AssetInventory.assetInstallationRequest(supporting: [m])?.downloadAndInstall()
            done(await AnalyzerEar.installed(m) ? 1 : 0)
        } catch {
            done(0)
        }
    }
}

/// 1 when a premium or enhanced voice is installed for the language.
@_cdecl("vouy_voice_live_natural")
public func vouyVoiceLiveNatural(_ language: UnsafePointer<CChar>?) -> Int32 {
    (voicePick(voiceLocale(language))?.quality ?? .default) == .default ? 0 : 1
}
