import Foundation

/// One accessibility audit finding for a `UiNode` tree (`design/48 §2.14`,
/// `§3.8`, `plan/59` Task 21).
struct A11yAuditIssue: Equatable, Hashable, Sendable, CustomStringConvertible {
    enum Kind: String, Equatable, Hashable, Sendable {
        case missingLabel
        case missingRole
        case duplicateNodeID
        case duplicateFocusOrder
        case duplicateA11yID
    }

    let kind: Kind
    let nodeID: StableID
    let detail: String

    var description: String {
        "\(kind.rawValue) at `\(nodeID)`: \(detail)"
    }
}

/// Pure accessibility audit over descriptors (`plan/59` Task 21,
/// `design/48 §2.14`).
///
/// Effective labels and roles combine explicit `A11yNode` metadata with the
/// closed per-kind leaf fields, so a descriptor never loses a label when the
/// presenter relies on a visible `label_key`/`text_key`. Structural leaves
/// (spacer/divider) are decorative and carry no label.
enum A11yAudit {
    /// The label a VoiceOver user hears for `node`, if any.
    static func effectiveLabel(of node: UiNode) -> I18nKey? {
        if let label = node.a11y?.labelKey, !label.isEmpty {
            return label
        }
        guard case .leaf(let leaf) = node.content else { return nil }
        switch leaf.fields {
        case .text(let textKey, let valueRef):
            return textKey ?? valueRef
        case .icon(_, let labelKey):
            return labelKey
        case .button(let labelKey, _, _):
            return labelKey
        case .toggle(let labelKey, _):
            return labelKey
        case .slider(let labelKey, _, _, _, _):
            return labelKey
        case .colorSwatch(let labelKey, _):
            return labelKey
        case .segmented(let options, _):
            return options.first?.labelKey
        case .menu(let labelKey, _):
            return labelKey
        case .spacer:
            return nil
        case .divider:
            return nil
        case .progress(let labelKey, _):
            return labelKey
        case .canvasSurface(_, let surfaceId, _):
            return surfaceId
        case .poster(_, _, _, let altKey):
            return altKey
        case .placeholder(let reasonKey, _, _):
            return reasonKey
        case .imageThumb(_, _, let altKey):
            return altKey
        case .canvasPreview(let previewRef, _):
            return previewRef
        }
    }

    /// The role a VoiceOver user gets for `node`, if any.
    static func effectiveRole(of node: UiNode) -> A11yRole? {
        if let role = node.a11y?.role {
            return role
        }
        guard case .leaf(let leaf) = node.content else { return nil }
        switch leaf.kind {
        case .text:
            return .staticText
        case .icon, .colorSwatch, .poster, .placeholder, .imageThumb, .canvasSurface:
            return .image
        case .button, .menu:
            return .button
        case .toggle:
            return .switchButton
        case .slider:
            return .slider
        case .segmented, .progress:
            return .adjustable
        case .spacer, .divider:
            return A11yRole.none
        case .canvasPreview:
            return .image
        }
    }

    /// True when `kind` is an interactive control that must carry a label and
    /// a non-`none` role.
    static func isInteractive(_ kind: LeafKind) -> Bool {
        switch kind {
        case .button, .toggle, .slider, .colorSwatch, .segmented, .menu, .text, .progress,
             .poster, .placeholder, .imageThumb, .canvasSurface:
            true
        case .icon, .spacer, .divider, .canvasPreview:
            false
        }
    }

    /// Audits one tree: unique ids/a11y ids/focus orders, labels and roles for
    /// every interactive/content leaf, and the resolved focus order.
    static func issues(in root: UiNode) -> [A11yAuditIssue] {
        var issues: [A11yAuditIssue] = []
        var nodeIDs: Set<StableID> = []
        var a11yIDs: Set<String> = []
        var focusOrders: Set<Int> = []

        func visit(_ node: UiNode) {
            if !nodeIDs.insert(node.id).inserted {
                issues.append(A11yAuditIssue(
                    kind: .duplicateNodeID,
                    nodeID: node.id,
                    detail: "duplicate node id"
                ))
            }
            if let a11yID = node.a11y?.a11yID {
                if !a11yIDs.insert(a11yID.rawValue).inserted {
                    issues.append(A11yAuditIssue(
                        kind: .duplicateA11yID,
                        nodeID: node.id,
                        detail: a11yID.rawValue
                    ))
                }
            }
            if let focus = node.focusOrder, !focusOrders.insert(focus).inserted {
                issues.append(A11yAuditIssue(
                    kind: .duplicateFocusOrder,
                    nodeID: node.id,
                    detail: "focusOrder \(focus)"
                ))
            }
            if case .leaf(let leaf) = node.content, isInteractive(leaf.kind) {
                if effectiveLabel(of: node) == nil {
                    issues.append(A11yAuditIssue(
                        kind: .missingLabel,
                        nodeID: node.id,
                        detail: leaf.kind.rawValue
                    ))
                }
                let role = effectiveRole(of: node)
                if role == nil || role == A11yRole.none {
                    issues.append(A11yAuditIssue(
                        kind: .missingRole,
                        nodeID: node.id,
                        detail: leaf.kind.rawValue
                    ))
                }
            }
            switch node.content {
            case .empty, .leaf, .pluginPanel:
                break
            case .stack(_, _, let children):
                for child in children { visit(child) }
            case .keyed(let child):
                visit(child)
            case .list(let items, _):
                for item in items { visit(item) }
            case .when(_, let then, let otherwise):
                visit(then)
                if let otherwise { visit(otherwise) }
            case .slot(_, let child):
                visit(child)
            }
        }

        visit(root)
        if (try? FocusOrder.resolve(root)) == nil {
            issues.append(A11yAuditIssue(
                kind: .duplicateFocusOrder,
                nodeID: root.id,
                detail: "focus order does not resolve"
            ))
        }
        return issues
    }

    /// The resolved focus order of a tree; returns `nil` when it does not
    /// resolve.
    static func focusOrder(in root: UiNode) -> FocusOrder? {
        try? FocusOrder.resolve(root)
    }
}
