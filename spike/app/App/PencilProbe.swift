import PencilKit
import UIKit

// R13: выдаёт ли система немедленный показ канве PencilKit на этом iPad.
//
// Здесь только наблюдение. Проба не просит у системы ничего (ячейка A): пассивное звено
// `UIUpdateLink` висит на сцене штриха и записывает, что система сама сказала об обновлении.
// Если она ни разу не сказала «покажем немедленно», включается ячейка B — та же сцена, но
// `wantsImmediatePresentation = true`: она отделяет «PencilKit не просит» от «система отказывает».
// Правило перехода объявлено в `runs/R13-pencilkit-probe.md` до счёта.
//
// `isLowLatencyEventDispatchConfirmed` не читается намеренно: в SDK написано, что чтение может
// само заставить систему выбрать низколатентную доставку, а проба должна быть пассивной.

final class PencilProbe: NSObject, PKCanvasViewDelegate {
    /// Сколько кадров штриха нужно на ячейку (план 51 §3.1).
    static let target = 300

    /// Самопроверка оснастки: без человека, вместо штриха — свои обновления сцены. Пишет отдельный
    /// журнал и в приёмку не входит; нужна, чтобы не потерять живой прогон из-за молчащего звена.
    static var selfCheck = false

    private let host: UIView
    private let fileURL: URL
    private let queue = DispatchQueue(label: "dev.fastform.r13log")

    private var canvas: PKCanvasView?
    private var link: UIUpdateLink?
    private var counter: UILabel?
    private var hint: UILabel?

    private var cell = "A"
    private var strokeActive = false
    private var strokeUpdates = 0
    private var expectedOne = 0
    private var updateIndex = 0
    private var finished = false

    private static let header =
        "обновление,ячейка,штрих,ожидается_немедленный_показ,фаза_низкой_задержки,"
        + "modelTime,estimatedPresentationTime,опережение_мс\n"

    init(host: UIView) {
        self.host = host
        let name = Self.selfCheck ? "r13-check.csv" : "r13-probe.csv"
        self.fileURL = LatencyLog.fileURL.deletingLastPathComponent()
            .appendingPathComponent(name)
        super.init()
    }

    // MARK: - запуск

    func start() {
        UIApplication.shared.isIdleTimerDisabled = true
        reset()

        let canvas = PKCanvasView(frame: host.bounds)
        canvas.backgroundColor = UIColor(white: 0.07, alpha: 1)
        canvas.isOpaque = true
        canvas.isScrollEnabled = false
        canvas.minimumZoomScale = 1
        canvas.maximumZoomScale = 1
        canvas.drawingPolicy = .pencilOnly
        canvas.tool = PKInkingTool(.pen, color: .white, width: 6)
        canvas.delegate = self
        canvas.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.addSubview(canvas)
        self.canvas = canvas

        let counter = UILabel(frame: .zero)
        counter.textColor = .white
        counter.font = .monospacedDigitSystemFont(ofSize: 20, weight: .semibold)
        counter.backgroundColor = UIColor(white: 0, alpha: 0.45)
        counter.textAlignment = .center
        counter.text = "кадров штриха: 0 / \(Self.target)"
        host.addSubview(counter)
        self.counter = counter

        let hint = UILabel(frame: .zero)
        hint.textColor = .systemYellow
        hint.font = .systemFont(ofSize: 17, weight: .medium)
        hint.numberOfLines = 0
        hint.textAlignment = .center
        hint.text = "Рисуйте пером длинные кривые по всей площади.\n"
            + "Пальцем и ладонью канва не реагирует — это и нужно."
        hint.backgroundColor = UIColor(white: 0, alpha: 0.45)
        host.addSubview(hint)
        self.hint = hint

        layoutProbe()

        // Пассивное звено: ничего не запрашивает, только получает сведения об обновлении.
        // `requiresContinuousUpdates` ставится строго после действий: на звене без фазовых действий
        // UIKit падает с SIGTRAP, и значение не важно — падает уже `false` (проверено крашем
        // 2026-11-25 00:07:56, кадр `-[UIUpdateLink setRequiresContinuousUpdates:]`).
        let link = UIUpdateLink(view: canvas)
        link.isEnabled = true
        link.wantsImmediatePresentation = false
        link.wantsLowLatencyEventDispatch = false
        link.addAction(to: .beforeCATransactionCommit) { [weak self] _, info in
            self?.record(info)
        }
        link.requiresContinuousUpdates = false
        self.link = link

        R5Log.write("R13: сцена готова, ячейка A (пассивная), цель %d кадров штриха",
                    Self.target)
        if Self.selfCheck { runSelfCheck() }
    }

    /// Проверка звена без человека: штриха нет, но обновления сцены идут — текст счётчика
    /// меняется 30 раз в секунду. Если журнал наполнится, оснастка жива и живой прогон
    /// не потеряется из-за молчащего звена; если нет — виноват не человек.
    private func runSelfCheck() {
        strokeActive = true
        var ticks = 0
        Timer.scheduledTimer(withTimeInterval: 1.0 / 30.0, repeats: true) { [weak self] timer in
            guard let self else { timer.invalidate(); return }
            ticks += 1
            self.counter?.text = "самопроверка: \(ticks)"
            self.canvas?.setNeedsDisplay()
            if ticks == 60 {
                timer.invalidate()
                R5Log.write("R13: самопроверка оснастки, обновлений %d, expected=1: %d",
                            self.strokeUpdates, self.expectedOne)
                self.finished = true
                self.strokeActive = false
            }
        }
    }

    private func layoutProbe() {
        let safe = host.safeAreaInsets
        let width = host.bounds.width
        counter?.frame = CGRect(x: (width - 280) / 2, y: safe.top + 8, width: 280, height: 36)
        hint?.frame = CGRect(x: 24, y: safe.top + 52, width: width - 48, height: 70)
        counter?.layer.cornerRadius = 8
        hint?.layer.cornerRadius = 8
    }

    func layout() {
        layoutProbe()
    }

    // MARK: - запись

    private func record(_ info: UIUpdateInfo) {
        guard !finished, strokeActive else { return }
        updateIndex += 1
        strokeUpdates += 1

        let immediate = info.isImmediatePresentationExpected
        let lowLatency = info.isPerformingLowLatencyPhases
        let lead = (info.estimatedPresentationTime - info.modelTime) * 1000
        if immediate { expectedOne += 1 }

        append(String(format: "%d,%@,1,%d,%d,%.6f,%.6f,%.3f",
                      updateIndex, cell, immediate ? 1 : 0, lowLatency ? 1 : 0,
                      info.modelTime, info.estimatedPresentationTime, lead))

        if strokeUpdates % 10 == 0 || strokeUpdates == Self.target {
            counter?.text = "кадров штриха: \(strokeUpdates) / \(Self.target)"
        }
        if strokeUpdates >= Self.target {
            closeCell()
        }
    }

    /// Закрытие ячейки: по объявленному правилу — A без единиц требует ячейки B.
    private func closeCell() {
        R5Log.write("R13: ячейка %@ набрана, %d кадров, expected=1: %d",
                    cell, strokeUpdates, expectedOne)
        if cell == "A" && expectedOne == 0 {
            cell = "B"
            strokeUpdates = 0
            expectedOne = 0
            link?.wantsImmediatePresentation = true
            canvas?.drawing = PKDrawing()
            counter?.text = "кадров штриха: 0 / \(Self.target)"
            hint?.text = "Ещё раз пять минут: та же канва, но мы теперь сами просим немедленный\n"
                + "показ. Система ответит, возможен ли он на этом экране."
            appendComment("ячейка B: wantsImmediatePresentation = true")
            R5Log.write("R13: ячейка B — заявка на немедленный показ включена")
            return
        }
        finished = true
        link?.isEnabled = false
        hint?.text = "Готово. Можно отложить перо: приложение само закончит прогон."
        R5Log.write("R13: конец")
    }

    // MARK: - делегат PencilKit

    func canvasViewDidBeginUsingTool(_ canvasView: PKCanvasView) {
        strokeActive = true
    }

    func canvasViewDidEndUsingTool(_ canvasView: PKCanvasView) {
        strokeActive = false
    }

    // MARK: - файл

    /// Чистый журнал: шапка есть, строк нет. Зовётся и из `-r13-reset`, и при старте пробы.
    static func resetFile() {
        let name = selfCheck ? "r13-check.csv" : "r13-probe.csv"
        let url = LatencyLog.fileURL.deletingLastPathComponent()
            .appendingPathComponent(name)
        DispatchQueue(label: "dev.fastform.r13reset").sync {
            try? FileManager.default.removeItem(at: url)
            try? header.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    private func reset() {
        queue.sync { Self.resetFile() }
    }

    private func append(_ line: String) {
        queue.async { [fileURL] in
            guard let handle = try? FileHandle(forWritingTo: fileURL) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data((line + "\n").utf8))
        }
    }

    /// Служебная строка `# …` в начале, а не комментарий посреди данных: разбирается отдельно.
    private func appendComment(_ text: String) {
        queue.async { [fileURL] in
            guard let handle = try? FileHandle(forWritingTo: fileURL) else { return }
            defer { try? handle.close() }
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(("# " + text + "\n").utf8))
        }
    }
}
