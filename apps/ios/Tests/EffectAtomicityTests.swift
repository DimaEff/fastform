import XCTest
@testable import FastFormDemo

final class EffectAtomicityTests: XCTestCase {
    func testTwoApplyEditIsInvalidEffectBeforeMutation() {
        let log = EventLog()
        let document = FakeDocumentEditing(log: log)
        let ui = RecordingUIApplier(log: log)
        let applier = EffectApplier(document: document, ui: ui)
        let effects: [Effect] = [
            .applyEdit(.group([testObjID])),
            .applyEdit(.delete([testObjID])),
        ]
        let result = applier.apply(
            effects,
            allowedEffects: [.applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        XCTAssertEqual(result.failureError, .invalidEffect)
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(document.appliedIntents.isEmpty)
        XCTAssertTrue(ui.transactions.isEmpty)
        XCTAssertTrue(log.events.isEmpty, "prevalidation mutates nothing")

        let runtimeDocument = FakeDocumentEditing()
        let runtimeUI = RecordingUIApplier()
        let runtime = SlotRuntime(document: runtimeDocument, ui: runtimeUI)
        let handler = TestSlotHandler<TestInput, TestOutput> { _ in
            successResult(
                contract: .commandResult,
                effects: [
                    .applyEdit(.delete([testObjID])),
                    .applyEdit(.transform(TransformIntent(
                        kind: .translate,
                        ids: [testObjID],
                        dx: 10, dy: 0, sx: 1, sy: 1, scale: 1, angle: 0,
                        pivot: nil
                    ))),
                ]
            )
        }
        XCTAssertEqual(
            runtime.invoke(
                makeSlotCall(kind: .command, allowed: [.applyEdit]),
                using: handler
            ).failureError,
            .invalidEffect
        )
        XCTAssertEqual(runtimeDocument.generation, 0)
        XCTAssertTrue(runtimeUI.transactions.isEmpty)
    }

    func testEffectApplierCommitsDocumentLastAndRollsBackUi() {
        let log = EventLog()
        let document = FakeDocumentEditing(log: log)
        document.failNext = true
        let ui = RecordingUIApplier(log: log)
        let applier = EffectApplier(document: document, ui: ui)
        let effects: [Effect] = [
            .select(SelectionSummary(ids: [testObjID])),
            .setCamera(CameraState(center: PointRef(x: 10, y: 20), zoom: 2)),
            .focus("canvas.root"),
            .applyEdit(.group([testObjID])),
        ]
        let result = applier.apply(
            effects,
            allowedEffects: [.select, .setCamera, .focus, .applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        XCTAssertEqual(result.failureError, .internalError)
        XCTAssertEqual(document.generation, 0)
        XCTAssertTrue(document.appliedIntents.isEmpty)
        XCTAssertEqual(log.events, [
            "ui.stage.select",
            "ui.stage.setCamera",
            "ui.stage.focus",
            "document.apply",
            "ui.rollback",
        ])
        XCTAssertEqual(ui.rollbackCount, 1)
        XCTAssertEqual(ui.commitCount, 0)
        XCTAssertTrue(ui.staged.isEmpty)

        // Success: document commits last, then the reversible UI transaction
        // commits.
        let okLog = EventLog()
        let okDocument = FakeDocumentEditing(log: okLog)
        let okUI = RecordingUIApplier(log: okLog)
        let okApplier = EffectApplier(document: okDocument, ui: okUI)
        let okResult = okApplier.apply(
            [.select(.empty), .applyEdit(.group([testObjID]))],
            allowedEffects: [.select, .applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        guard case .success(let applied) = okResult else {
            return XCTFail("atomic apply must succeed: \(okResult)")
        }
        XCTAssertEqual(applied.effectCount, 2)
        XCTAssertTrue(applied.documentMutated)
        XCTAssertEqual(applied.generation, 1)
        XCTAssertEqual(okLog.events, [
            "ui.stage.select",
            "document.apply",
            "ui.commit",
        ])
        let documentIndex = okLog.events.firstIndex(of: "document.apply")
        let commitIndex = okLog.events.firstIndex(of: "ui.commit")
        XCTAssertNotNil(documentIndex)
        XCTAssertNotNil(commitIndex)
        XCTAssertLessThan(documentIndex!, commitIndex!)

        // A host-internal failure after the document commit is `internalError`
        // and never rolls back a committed document.
        let postLog = EventLog()
        let postDocument = FakeDocumentEditing(log: postLog)
        let postUI = RecordingUIApplier(log: postLog)
        postUI.failCommit = true
        let postApplier = EffectApplier(document: postDocument, ui: postUI)
        let postResult = postApplier.apply(
            [.select(.empty), .applyEdit(.group([testObjID]))],
            allowedEffects: [.select, .applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        XCTAssertEqual(postResult.failureError, .internalError)
        XCTAssertEqual(postDocument.generation, 1, "document already committed")
        XCTAssertEqual(postLog.events, [
            "ui.stage.select",
            "document.apply",
            "ui.commit",
        ])
    }

    func testAtomicEffectsLeaveDocumentUnchangedOnFailure() {
        let log = EventLog()
        let document = FakeDocumentEditing(log: log)
        let ui = RecordingUIApplier(log: log)
        let applier = EffectApplier(document: document, ui: ui)

        guard case .success = applier.apply(
            [.applyEdit(.group([testObjID]))],
            allowedEffects: [.applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        ) else {
            return XCTFail("baseline edit must succeed")
        }
        let baselineGeneration = document.generation
        let baselineBytes = document.bytes
        let baselineIntents = document.appliedIntents.count
        XCTAssertEqual(baselineGeneration, 1)

        document.failNext = true
        let failure = applier.apply(
            [.select(SelectionSummary(ids: [testObjID])), .applyEdit(.delete([testObjID]))],
            allowedEffects: [.select, .applyEdit],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        XCTAssertEqual(failure.failureError, .internalError)
        XCTAssertEqual(document.generation, baselineGeneration)
        XCTAssertEqual(document.bytes, baselineBytes)
        XCTAssertEqual(document.appliedIntents.count, baselineIntents)
        XCTAssertEqual(ui.rollbackCount, 1)
        XCTAssertTrue(ui.staged.isEmpty)

        // Invalid effects fail before any mutation and before any UI staging.
        document.failNext = false
        let invalid = applier.apply(
            [.select(.empty), .focus("canvas.root")],
            allowedEffects: [.select],
            slot: .toolbar,
            kind: .command,
            origin: .host
        )
        XCTAssertEqual(invalid.failureError, .invalidEffect)
        XCTAssertEqual(document.generation, baselineGeneration)
        XCTAssertEqual(document.bytes, baselineBytes)
        XCTAssertTrue(ui.staged.isEmpty)
    }
}
