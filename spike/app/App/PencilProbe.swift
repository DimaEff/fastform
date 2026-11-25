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
//
// R13b: то же самое, но звено ставится на сцену (`UIUpdateLink(windowScene:)`), а не на вид. Так
// его называет ревью P2: флаг немедленного показа может принадлежать конкретному звену, и в R13
// видовое звено дало ноль. Здесь же флаг читается дважды за обновление (до и после коммита
// `CATransaction` — в SDK сказано, что он может меняться в течение обновления), а заявка после
// установки перечитывается обратно и попадает в журнал.

final class PencilProbe: NSObject, PKCanvasViewDelegate {
    /// Сколько кадров штриха нужно на ячейку (план 51 §3.1).
    static let target = 300

    /// Самопроверка оснастки: без человека, вместо штриха — свои обновления сцены. Пишет отдельный
    /// журнал и в приёмку не входит; нужна, чтобы не потерять живой прогон из-за молчащего звена.
    static var selfCheck = false

    /// Какое звено ставится: `false` — R13, звено вида; `true` — R13b, звено сцены.
    static var sceneLink = false

    /// Только для самопроверки: включить заявку на немедленный показ сразу при старте и записать
    /// в журнал, что читается обратно. Нужна, чтобы отделить «свойство не применяется» от
    /// «геттер не отдаёт установленное значение» — живой прогон показал второе.
    static var requestInSelfCheck = false

    /// R13c: заявка пишется как состояние программы (`наша_заявка`) отдельно от перечитывания
    /// геттера (`перечитано`). Геттер на этом iPadOS всегда отдаёт 0, поэтому приёмка R13b,
    /// требовавшая перечитывания = 1, живому журналу отказала (см. `runs/R13c-…`).
    static var splitRequest = false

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
    private var requestOne = 0
    private var beforeCalls = 0
    private var updateIndex = 0
    private var finished = false

    /// R13c: 1 после того, как в этой пробе выставили `wantsImmediatePresentation = true`.
    private var ourRequest = 0

    /// Флаг, снятый на `.beforeCATransactionCommit`; строка пишется на `.afterCATransactionCommit`.
    private var beforeImmediate: Int?

    private var label: String { Self.splitRequest ? "R13c" : (Self.sceneLink ? "R13b" : "R13") }

    private static var header: String {
        if splitRequest {
            return "обновление,ячейка,штрих,ожидается_до_коммита,ожидается_после_коммита,"
                + "фаза_низкой_задержки,наша_заявка,перечитано,"
                + "modelTime,estimatedPresentationTime,опережение_мс\n"
        }
        if sceneLink {
            return "обновление,ячейка,штрих,ожидается_до_коммита,ожидается_после_коммита,"
                + "фаза_низкой_задержки,заявка_на_немедленный_показ,"
                + "modelTime,estimatedPresentationTime,опережение_мс\n"
        }
        return "обновление,ячейка,штрих,ожидается_немедленный_показ,фаза_низкой_задержки,"
            + "modelTime,estimatedPresentationTime,опережение_мс\n"
    }

    private static var fileName: String {
        if splitRequest { return selfCheck ? "r13c-check.csv" : "r13c-probe.csv" }
        if selfCheck { return sceneLink ? "r13b-check.csv" : "r13-check.csv" }
        return sceneLink ? "r13b-probe.csv" : "r13-probe.csv"
    }

    init(host: UIView) {
        self.host = host
        self.fileURL = LatencyLog.fileURL.deletingLastPathComponent()
            .appendingPathComponent(Self.fileName)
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
        //
        // R13b: звено сцены вместо звена вида. Сцены может не быть — тогда звена нет вовсе:
        // молчаливая подмена на видовое звено выдала бы чужой ответ за ответ сцены.
        let link: UIUpdateLink
        if Self.sceneLink {
            guard let scene = canvas.window?.windowScene else {
                R5Log.write("%@: сцены нет — звено не поставлено", label)
                appendComment("звено: сцены нет, звено не поставлено")
                hint.text = "Сцена не нашлась: звена нет. Скажите «не пошло» — разбор на агенте."
                return
            }
            link = UIUpdateLink(windowScene: scene)
        } else {
            link = UIUpdateLink(view: canvas)
        }
        link.isEnabled = true
        link.wantsImmediatePresentation = false
        link.wantsLowLatencyEventDispatch = false
        if Self.sceneLink {
            // Две фазы: флаг «ожидается немедленный показ» в SDK может меняться в течение
            // обновления, поэтому он снимается до коммита и после, а строка пишется после.
            link.addAction(to: .beforeCATransactionCommit) { [weak self] link, info in
                self?.markBefore(info, link: link)
            }
            link.addAction(to: .afterCATransactionCommit) { [weak self] link, info in
                self?.recordAfter(info, link: link)
            }
        } else {
            link.addAction(to: .beforeCATransactionCommit) { [weak self] _, info in
                self?.record(info)
            }
        }
        link.requiresContinuousUpdates = false
        self.link = link

        if Self.requestInSelfCheck {
            link.wantsImmediatePresentation = true
            ourRequest = 1
            R5Log.write("%@: самопроверка заявки, установлено true, перечитано сразу: %d",
                        label, link.wantsImmediatePresentation ? 1 : 0)
        }

        R5Log.write("%@: сцена готова, звено %@, ячейка A (пассивная), цель %d кадров штриха",
                    label, Self.sceneLink ? "сцены" : "вида", Self.target)
        if Self.sceneLink {
            appendComment("звено: UIUpdateLink(windowScene:)")
        }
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
                R5Log.write("%@: самопроверка оснастки, обновлений %d, expected=1: %d, "
                            + "заявка перечитана = 1: %d",
                            self.label, self.strokeUpdates, self.expectedOne, self.requestOne)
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

        advance()
    }

    /// R13b, первая половина строки: снимаем флаг до коммита `CATransaction`. Пишем его только
    /// если кадр приходится на штрих; строка появится на второй фазе того же обновления.
    private func markBefore(_ info: UIUpdateInfo, link: UIUpdateLink) {
        // Опыт: читается ли заявка внутри самого обновления — там, где флаг «ожидается» живёт.
        if Self.requestInSelfCheck, beforeCalls < 3 {
            beforeCalls += 1
            R5Log.write("%@: до коммита, заявка перечитана: %d, ожидается: %d",
                        label, link.wantsImmediatePresentation ? 1 : 0,
                        info.isImmediatePresentationExpected ? 1 : 0)
        }
        guard !finished, strokeActive else { beforeImmediate = nil; return }
        beforeImmediate = info.isImmediatePresentationExpected ? 1 : 0
    }

    /// R13b, вторая половина: флаг после коммита, перечитанная заявка и времена. Время и фаза
    /// низкой задержки берутся здесь же — все значения строки относятся к одному обновлению.
    private func recordAfter(_ info: UIUpdateInfo, link: UIUpdateLink) {
        guard !finished else { beforeImmediate = nil; return }
        guard let before = beforeImmediate else { return }
        beforeImmediate = nil
        updateIndex += 1
        strokeUpdates += 1

        let after = info.isImmediatePresentationExpected ? 1 : 0
        let lowLatency = info.isPerformingLowLatencyPhases ? 1 : 0
        let request = link.wantsImmediatePresentation ? 1 : 0
        let lead = (info.estimatedPresentationTime - info.modelTime) * 1000
        if before == 1 || after == 1 { expectedOne += 1 }
        if request == 1 { requestOne += 1 }

        if Self.splitRequest {
            append(String(format: "%d,%@,1,%d,%d,%d,%d,%d,%.6f,%.6f,%.3f",
                          updateIndex, cell, before, after, lowLatency, ourRequest, request,
                          info.modelTime, info.estimatedPresentationTime, lead))
        } else {
            append(String(format: "%d,%@,1,%d,%d,%d,%d,%.6f,%.6f,%.3f",
                          updateIndex, cell, before, after, lowLatency, request,
                          info.modelTime, info.estimatedPresentationTime, lead))
        }

        advance()
    }

    private func advance() {
        if strokeUpdates % 10 == 0 || strokeUpdates == Self.target {
            counter?.text = "кадров штриха: \(strokeUpdates) / \(Self.target)"
        }
        if strokeUpdates >= Self.target {
            closeCell()
        }
    }

    /// Закрытие ячейки: по объявленному правилу — A без единиц требует ячейки B.
    private func closeCell() {
        R5Log.write("%@: ячейка %@ набрана, %d кадров, expected=1: %d",
                    label, cell, strokeUpdates, expectedOne)
        if cell == "A" && expectedOne == 0 {
            cell = "B"
            strokeUpdates = 0
            expectedOne = 0
            link?.wantsImmediatePresentation = true
            ourRequest = 1
            canvas?.drawing = PKDrawing()
            counter?.text = "кадров штриха: 0 / \(Self.target)"
            hint?.text = "Ещё раз пять минут: та же канва, но мы теперь сами просим немедленный\n"
                + "показ. Система ответит, возможен ли он на этом экране."
            appendComment("ячейка B: wantsImmediatePresentation = true")
            if Self.splitRequest {
                // Та же ветка, что и установка: строка подтверждает порядок, а не ответ системы.
                appendComment("заявка: установлено true, перечитано "
                              + (link?.wantsImmediatePresentation == true ? "1" : "0"))
            }
            R5Log.write("%@: ячейка B — заявка на немедленный показ включена, перечитано: %@",
                        label, link?.wantsImmediatePresentation == true ? "1" : "0")
            return
        }
        finished = true
        link?.isEnabled = false
        hint?.text = "Готово. Можно отложить перо: приложение само закончит прогон."
        R5Log.write("%@: конец", label)
    }

    // MARK: - делегат PencilKit

    func canvasViewDidBeginUsingTool(_ canvasView: PKCanvasView) {
        strokeActive = true
    }

    func canvasViewDidEndUsingTool(_ canvasView: PKCanvasView) {
        strokeActive = false
    }

    // MARK: - файл

    /// Чистый журнал: шапка есть, строк нет. Зовётся и из `-r13-reset`/`-r13b-reset`, и при
    /// старте пробы.
    static func resetFile() {
        let url = LatencyLog.fileURL.deletingLastPathComponent()
            .appendingPathComponent(fileName)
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
