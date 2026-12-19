import Foundation

/// Host-owned validation/render seam for the `object-content` subtree
/// (`design/48 §4.8`, `§3.10`).
///
/// It is not a `slot`: the allowed vocabulary is `text`, `icon`,
/// `image-thumb`, `poster`, `placeholder`, `stack`, `list` and `when`.
/// Unknown or unavailable payloads and plugin failures become placeholders;
/// the rest of the canvas stays alive. Task 14 builds the concrete renderer
/// on top of this seam.
enum ObjectContentView {
    static let maxDepth = ObjectContentValidation.maxDepth
    static let maxNodes = ObjectContentValidation.maxNodes
    static let maxBytes = ObjectContentValidation.maxBytes
    static let allowedKinds = ObjectContentValidation.allowedKinds
    static let forbiddenKinds = ObjectContentValidation.forbiddenKinds

    /// Validates one wire kind against the restricted vocabulary.
    static func validate(kind: String) -> Result<ObjectContentNode.Kind, SlotError> {
        ObjectContentValidation.validate(kind: kind)
    }

    /// Validates one typed node tree (depth ≤ 8, nodes ≤ 200, bounded bytes).
    static func validate(_ node: ObjectContentNode) -> Result<ObjectContentNode, SlotError> {
        ObjectContentValidation.validate(node)
    }

    /// Validates untrusted `ObjectViewOutput` at the host boundary.
    ///
    /// A raw kind outside the vocabulary — including `slot`, `canvas-surface`
    /// and host chrome — is `.invalidOutput`.
    static func validate(_ output: ObjectViewOutput) -> Result<ObjectContentNode, SlotError> {
        ObjectContentValidation.validate(output)
    }

    /// Renders a validated output, turning invalid output into a placeholder.
    static func render(_ output: ObjectViewOutput) -> ObjectContentRender {
        switch validate(output) {
        case .success(let node):
            return .content(node)
        case .failure:
            return .placeholder(ObjectPlaceholder(reason: .invalidOutput, originalBytes: []))
        }
    }

    /// Static seam used when no host object registry entry is available.
    static func render(payload: ObjectPayload) -> ObjectContentRender {
        .placeholder(ObjectPlaceholder(
            reason: .unavailable,
            typeId: payload.typeId,
            originalType: payload.originalType,
            originalBytes: payload.originalBytes
        ))
    }
}
