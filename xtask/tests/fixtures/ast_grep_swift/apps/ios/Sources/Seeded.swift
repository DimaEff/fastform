import Foundation

// Comments may mention ChangeSet, encode_change_set, decode_change_set,
// FieldPatch, Op:: and OrderKey:: without being code.
struct AllowedMentions {
    let proposal = ChangeSetProposal()
    let opacity = Opacity.opaque
    let eraseOp = "EraseOp::Delete"
}

func seededForbidden() {
    let a = encode_change_set()
    let b = decode_change_set()
    let c = ChangeSet()
    let d = Op::Add
    let e = FieldPatch()
    let f = OrderKey::parse()
}
