import Foundation

/// Reversible host UI transaction used by `EffectApplier`.
protocol SlotUITransaction: AnyObject {
    func stage(_ effect: Effect) throws
    func commit() throws
    func rollback()
}

/// Host UI boundary; the effect applier is the only caller that stages
/// non-document effects.
protocol SlotUIEffectApplying: AnyObject {
    func beginTransaction() -> SlotUITransaction
}

/// Default no-op UI transaction used by tests that only observe the document.
final class NoopSlotUITransaction: SlotUITransaction {
    func stage(_ effect: Effect) throws {}
    func commit() throws {}
    func rollback() {}
}

/// Default no-op UI applier.
final class NoopSlotUIApplier: SlotUIEffectApplying {
    func beginTransaction() -> SlotUITransaction { NoopSlotUITransaction() }
}

/// Host-owned all-or-nothing effect applier (`design/48 §3.10`).
///
/// It prevalidates at most one `applyEdit`, authorizes every effect and
/// validates arguments before any mutation; applies non-document effects
/// reversibly; commits the document last through `DocumentEditing`; and rolls
/// the UI transaction back if the commit fails.
final class EffectApplier {
    struct Applied: Equatable, Sendable {
        var effectCount: Int
        var documentMutated: Bool
        var generation: UInt64?
    }

    let document: DocumentEditing
    let ui: SlotUIEffectApplying
    let requiredCaps: RequiredCapTable
    let authority: CapabilityAuthority

    init(
        document: DocumentEditing,
        ui: SlotUIEffectApplying = NoopSlotUIApplier(),
        requiredCaps: RequiredCapTable = RequiredCapTable(),
        authority: CapabilityAuthority = CapabilityAuthority()
    ) {
        self.document = document
        self.ui = ui
        self.requiredCaps = requiredCaps
        self.authority = authority
    }

    func apply(
        _ effects: [Effect],
        allowedEffects: Set<EffectKind>,
        slot: SlotId?,
        kind: SlotKind,
        origin: SlotOrigin
    ) -> Result<Applied, SlotError> {
        // 1. Prevalidate: at most one document edit, before any mutation.
        var editIntent: EditIntent?
        for effect in effects {
            if case .applyEdit(let intent) = effect {
                guard editIntent == nil else {
                    return .failure(.invalidEffect)
                }
                editIntent = intent
            }
        }

        // 2. Authorize every effect and validate all arguments before any
        // effect runs; the first failing effect stops the whole batch.
        for effect in effects {
            if let error = requiredCaps.authorize(
                effect,
                allowedEffects: allowedEffects,
                slot: slot,
                kind: kind,
                origin: origin,
                authority: authority
            ) {
                return .failure(error)
            }
            guard Self.isValid(effect) else {
                return .failure(.invalidEffect)
            }
        }

        if effects.isEmpty {
            return .success(Applied(effectCount: 0, documentMutated: false, generation: nil))
        }

        // Read-only recovery rejects any document mutation before staging UI
        // effects (`design/48 §1.7`, D5(a)).
        if editIntent != nil, document.isReadOnly {
            return .failure(.denied)
        }

        // 3. Stage non-document effects reversibly in order.
        let uiEffects = effects.filter { effect in
            if case .applyEdit = effect { return false }
            return true
        }
        var transaction: SlotUITransaction?
        if !uiEffects.isEmpty {
            let active = ui.beginTransaction()
            transaction = active
            for effect in uiEffects {
                do {
                    try active.stage(effect)
                } catch {
                    active.rollback()
                    return .failure(Self.mapHostError(error))
                }
            }
        }

        // 4. Commit the document last. A commit failure rolls the UI back and
        // leaves the document unchanged.
        var generation: UInt64?
        if let editIntent {
            do {
                let receipt = try document.apply(editIntent)
                generation = receipt.generation
            } catch DocumentEditingError.readOnly {
                transaction?.rollback()
                return .failure(.denied)
            } catch {
                transaction?.rollback()
                return .failure(.internalError)
            }
        }

        // 5. Finish the UI transaction. A host-internal failure after the
        // document commit is reported honestly as `.internalError`.
        if let transaction {
            do {
                try transaction.commit()
            } catch {
                return .failure(Self.mapHostError(error))
            }
        }

        return .success(Applied(
            effectCount: effects.count,
            documentMutated: editIntent != nil,
            generation: generation
        ))
    }

    private static func mapHostError(_ error: Error) -> SlotError {
        if let slotError = error as? SlotError {
            return slotError
        }
        return .internalError
    }

    // MARK: - Argument validation

    private static func isValid(_ effect: Effect) -> Bool {
        switch effect {
        case .applyEdit(let intent):
            return isValid(intent)
        case .beginTool, .commitTool, .cancelTool, .requestRender:
            return true
        case .select(let selection):
            return selection.ids.count <= SlotContractLimits.maxEditIds
                && isValid(selection.bounds)
        case .setCamera(let camera):
            return camera.center.x.isFinite
                && camera.center.y.isFinite
                && camera.zoom.isFinite
                && (CameraState.minZoom...CameraState.maxZoom).contains(camera.zoom)
        case .openDialog, .haptic, .announce:
            return true
        case .focus(let node):
            return SlotContractLimits.isValidStableID(node)
        case .persistPreference(_, let value):
            return value.isValid
        }
    }

    private static func isValid(_ intent: EditIntent) -> Bool {
        switch intent {
        case .delete(let ids):
            return isValid(ids: ids)
        case .transform(let transform):
            guard isValid(ids: transform.ids),
                  transform.dx.isFinite, transform.dy.isFinite,
                  transform.sx.isFinite, transform.sy.isFinite,
                  transform.scale.isFinite, transform.angle.isFinite
            else { return false }
            if let pivot = transform.pivot {
                return pivot.x.isFinite && pivot.y.isFinite
            }
            return true
        case .reorder(let ids, _):
            return isValid(ids: ids)
        case .group(let ids):
            return isValid(ids: ids)
        case .ungroup:
            return true
        case .restyle, .insertImage, .insertEmbedded:
            // Stub for the Task 5 red commit; validation lands in the feature
            // commit.
            return false
        }
    }

    private static func isValid(ids: [ObjIdRef]) -> Bool {
        (1...SlotContractLimits.maxEditIds).contains(ids.count)
    }

    private static func isValid(_ bounds: RectRef?) -> Bool {
        guard let bounds else { return true }
        return bounds.x.isFinite && bounds.y.isFinite
            && bounds.w.isFinite && bounds.h.isFinite
    }
}
