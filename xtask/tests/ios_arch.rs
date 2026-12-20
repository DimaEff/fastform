//! `xtask ios arch-check`: FSD-lite module boundaries enforced by a source
//! scan over paths and qualified type names (plan/59 Task 10, design/48
//! §6.1–§6.5).
//!
//! The fixture tests build throwaway `apps/ios/Sources` trees; the layout
//! tests inspect the real repository after the M2 move.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use xtask::checks::Violation;

/// Repository root derived from the `xtask` manifest.
fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .expect("repository root resolves")
}

/// Writes a file under `root`, creating parent directories.
fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("fixture directory is created");
    }
    std::fs::write(path, contents).expect("fixture file is written");
}

/// Writes a file under `apps/ios/Sources`.
fn write_source(root: &Path, relative: &str, contents: &str) {
    write(root, &format!("apps/ios/Sources/{relative}"), contents);
}

/// True when any violation points at a path containing `needle`.
fn points_at(violations: &[Violation], needle: &str) -> bool {
    violations
        .iter()
        .any(|violation| violation.path.to_string_lossy().contains(needle))
}

/// The first violation whose path contains `needle`.
fn violation_at<'a>(violations: &'a [Violation], needle: &str) -> &'a Violation {
    violations
        .iter()
        .find(|violation| violation.path.to_string_lossy().contains(needle))
        .unwrap_or_else(|| panic!("no violation at `{needle}`: {violations:?}"))
}

/// Collects every `.swift` file under `directory` into a map by file name.
fn swift_file_names(directory: &Path) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for entry in walkdir::WalkDir::new(directory) {
        let entry = entry.expect("source tree walks");
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "swift")
        {
            continue;
        }
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .expect("file name is UTF-8")
            .to_owned();
        *counts.entry(name).or_insert(0) += 1;
    }
    counts
}

#[test]
fn arch_check_flags_real_reference_without_import() {
    // Shared/** may not reference Entities types even without an import
    // statement: the check indexes declarations and scans identifiers.
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Entities/Canvas/Camera.swift",
        "struct Camera {\n    var zoom: Float = 1\n}\n",
    );
    write_source(
        root,
        "Shared/Contracts/Leak.swift",
        "enum Leak {\n    static let camera: Camera? = nil\n}\n",
    );

    let violations = xtask::ios::arch_check(root);
    assert!(
        !violations.is_empty(),
        "Shared/Contracts referencing an Entities type must be flagged"
    );
    let leak = violation_at(&violations, "Shared/Contracts/Leak.swift");
    assert_eq!(leak.line, 2);
    assert_eq!(leak.rule, "ios-arch");
    assert!(
        !points_at(&violations, "Shared/Contracts/Leak.swift")
            || !violations.iter().any(|violation| violation.line == 1),
        "the declaration line is not the reference: {violations:?}"
    );
}

#[test]
fn arch_check_flags_import_violation() {
    // Entities may not import Features; an import alone is a forbidden edge.
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Entities/Document/Session.swift",
        "import Features\n\nstruct Session {}\n",
    );

    let violations = xtask::ios::arch_check(root);
    let session = violation_at(&violations, "Entities/Document/Session.swift");
    assert_eq!(
        session.line, 1,
        "the import line is reported: {violations:?}"
    );
    assert_eq!(session.rule, "ios-arch");
}

#[test]
fn arch_check_flags_shared_ui_to_entities() {
    // Shared/UI is below Entities and may not reference it.
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Entities/Canvas/Camera.swift",
        "struct Camera {\n    var zoom: Float = 1\n}\n",
    );
    write_source(
        root,
        "Shared/UI/Render/CanvasView.swift",
        "struct CanvasView {\n    var camera: Camera\n}\n",
    );

    let violations = xtask::ios::arch_check(root);
    let view = violation_at(&violations, "Shared/UI/Render/CanvasView.swift");
    assert_eq!(view.line, 2);
    assert_eq!(view.rule, "ios-arch");
}

#[test]
fn arch_check_accepts_layering() {
    // App -> Screens -> Features -> Entities -> Shared with legal edges and
    // a handler that stays off Shared/FFI produces zero violations.
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Shared/Contracts/DocumentEditing.swift",
        "protocol DocumentEditing {\n    func apply() throws\n}\n",
    );
    write_source(
        root,
        "Shared/UI/Render/DescriptorRenderer.swift",
        "import Foundation\n\nstruct DescriptorRenderer {\n    let label: String = \"ok\"\n}\n",
    );
    write_source(
        root,
        "Shared/State/UiStateStore.swift",
        "import Foundation\n\nfinal class UiStateStore {\n    let editing: DocumentEditing\n\n    init(editing: DocumentEditing) {\n        self.editing = editing\n    }\n}\n",
    );
    write_source(
        root,
        "Entities/Canvas/Camera.swift",
        "struct Camera {\n    var zoom: Float = 1\n}\n",
    );
    write_source(
        root,
        "Entities/Document/DocumentSession.swift",
        "struct DocumentSession {\n    let editing: DocumentEditing\n}\n",
    );
    write_source(
        root,
        "Features/Drawing/Platform/MetalCanvasView.swift",
        "final class MetalCanvasView {\n    let camera: Camera\n    let session: DocumentSession\n    let state: UiStateStore\n\n    init(camera: Camera, session: DocumentSession, state: UiStateStore) {\n        self.camera = camera\n        self.session = session\n        self.state = state\n    }\n}\n",
    );
    write_source(
        root,
        "Features/Tools/ToolPalettePresenter.swift",
        "struct ToolPalettePresenter {\n    let session: DocumentSession\n}\n",
    );
    write_source(
        root,
        "Features/Tools/ToolSlotHandler.swift",
        "struct ToolSlotHandler {\n    let presenter: ToolPalettePresenter\n}\n",
    );
    write_source(
        root,
        "Screens/Canvas/CanvasScreen.swift",
        "struct CanvasScreen {\n    let canvas: MetalCanvasView\n    let palette: ToolPalettePresenter\n}\n",
    );
    write_source(
        root,
        "App/RootView.swift",
        "import SwiftUI\n\nstruct RootView {\n    let screen: CanvasScreen\n}\n",
    );

    let violations = xtask::ios::arch_check(root);
    assert!(
        violations.is_empty(),
        "a correctly layered tree must pass: {violations:?}"
    );
}

#[test]
fn contracts_do_not_import_ffi() {
    // Shared/Contracts is the neutral DTO layer and may not import Shared/FFI.
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Shared/FFI/FastForm.swift",
        "final class FastForm {}\n",
    );
    write_source(
        root,
        "Shared/Contracts/Leak.swift",
        "import Shared.FFI\n\nstruct Leak {}\n",
    );

    let violations = xtask::ios::arch_check(root);
    let leak = violation_at(&violations, "Shared/Contracts/Leak.swift");
    assert_eq!(leak.line, 1);
    assert_eq!(leak.rule, "ios-arch");
}

#[test]
fn arch_check_flags_handler_ffi_import_and_reference() {
    // design/48 §6.3: **/*Handler.swift and **/*Plugin.swift do not import
    // Shared/FFI, even when their layer could otherwise reach Shared.
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    write_source(
        root,
        "Shared/FFI/FastForm.swift",
        "final class FastForm {}\n",
    );
    write_source(
        root,
        "Features/Tools/BrushHandler.swift",
        "import Shared.FFI\n\nstruct BrushHandler {\n    let bridge: FastForm\n}\n",
    );

    let violations = xtask::ios::arch_check(root);
    assert!(
        points_at(&violations, "Features/Tools/BrushHandler.swift"),
        "a handler importing or using FFI must be flagged: {violations:?}"
    );
    assert!(
        violations.iter().any(|violation| violation
            .path
            .to_string_lossy()
            .contains("BrushHandler.swift")
            && violation.line == 1),
        "the forbidden import line must be reported: {violations:?}"
    );
    assert!(
        violations.iter().any(|violation| violation
            .path
            .to_string_lossy()
            .contains("BrushHandler.swift")
            && violation.line == 4),
        "the handler's FFI type reference must be reported: {violations:?}"
    );
}

#[test]
fn m2_files_moved_not_duplicated() {
    let root = repository_root();
    let sources = root.join("apps/ios/Sources");
    let old_paths = [
        "Canvas/CanvasScreen.swift",
        "Canvas/MetalCanvasView.swift",
        "Canvas/Renderer.swift",
        "Canvas/CanvasCamera.swift",
        "Bridge/SampleMapping.swift",
        "Bridge/FastForm.swift",
        "Diag/PushLog.swift",
    ];
    let new_paths = [
        "Screens/Canvas/CanvasScreen.swift",
        "Features/Drawing/Platform/MetalCanvasView.swift",
        "Features/Drawing/Platform/MetalRenderer.swift",
        "Features/Drawing/Platform/StrokeInput.swift",
        "Entities/Canvas/Camera.swift",
        "Shared/FFI/FastForm.swift",
        "Shared/Diagnostics/PushLog.swift",
    ];

    for old in old_paths {
        assert!(
            !sources.join(old).exists(),
            "old M2 path `{old}` must not remain"
        );
    }
    for new in new_paths {
        assert!(sources.join(new).is_file(), "M2 file must exist at `{new}`");
    }

    let counts = swift_file_names(&sources);
    for name in [
        "CanvasScreen.swift",
        "MetalCanvasView.swift",
        "MetalRenderer.swift",
        "StrokeInput.swift",
        "Camera.swift",
        "FastForm.swift",
        "PushLog.swift",
    ] {
        assert_eq!(
            counts.get(name).copied(),
            Some(1),
            "`{name}` must exist exactly once under Sources, got {counts:?}"
        );
    }
}

#[test]
fn repository_arch_check_is_clean() {
    let violations = xtask::ios::arch_check(&repository_root());
    assert!(
        violations.is_empty(),
        "the repository must satisfy the FSD-lite rules: {violations:?}"
    );
}

/// Seeds the M5 scoped Features→FFI rule (`design/50 §10.4`, `plan/60` Task 5):
/// Inspector and new M5 files never touch FFI, M4 legacy presenters stay
/// allowlisted, and masked comments/strings plus neutral Contract types are
/// ignored.
#[test]
#[allow(non_snake_case, reason = "named xtask test required by plan/60 Task 5")]
#[allow(
    clippy::too_many_lines,
    reason = "one named test seeds the clean scene, the allowlist and every scoped FFI violation"
)]
fn testArchCheckAllowsNewFilesAndBlocksFeaturesFFI() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();

    write_source(
        root,
        "Shared/Contracts/ExportDocumentSource.swift",
        "protocol ExportDocumentSource: AnyObject {\n    var objectCount: Int { get }\n}\n",
    );
    write_source(
        root,
        "Shared/Contracts/ChangeSetProposal.swift",
        "struct ChangeSetProposal {\n    var summary: String\n}\n",
    );
    write_source(
        root,
        "Shared/FFI/FastForm.swift",
        "final class FastForm {\n    var objectCount: Int { 0 }\n}\n\nstruct FastFormError: Error {}\n",
    );
    write_source(
        root,
        "Shared/FFI/ExportDocumentSourceAdapter.swift",
        "extension FastForm: ExportDocumentSource {\n    func exportBounds() throws -> RectRef { RectRef(x: 0, y: 0, w: 1, h: 1) }\n}\n",
    );

    // Allowed: contract references, masked comments/strings and ChangeSetProposal.
    write_source(
        root,
        "Features/Export/ExportPresenter.swift",
        "import Foundation\n\n// history: ff_edit_restyle and FastForm must stay masked comments\nstruct ExportPresenter {\n    let source: ExportDocumentSource?\n    let proposal = ChangeSetProposal(summary: \"FastForm\")\n    let creator = \"kCGPDFContextCreator: \\\"FastForm\\\"\"\n}\n",
    );
    write_source(
        root,
        "Features/Inspector/InspectorPresenter.swift",
        "struct InspectorPresenter {\n    let title = \"inspector\"\n}\n",
    );

    // Legacy allowlist: M4 presenters with existing FFI references remain ok.
    write_source(
        root,
        "Features/Library/LibraryPresenter.swift",
        "import Shared.FFI\n\nstruct LibraryPresenter {\n    let bridge: FastForm?\n}\n",
    );
    write_source(
        root,
        "Features/Tools/BrushPanelPresenter.swift",
        "struct BrushPanelPresenter {\n    let catalog: FfBrushCatalog?\n}\n",
    );
    write_source(
        root,
        "Features/Recovery/RecoveryPresenter.swift",
        "struct RecoveryPresenter {\n    let failure: FastFormError?\n}\n",
    );
    write_source(
        root,
        "Features/Drawing/CanvasPresenter.swift",
        "struct CanvasPresenter {\n    let bridge: FastForm?\n}\n",
    );
    write_source(
        root,
        "Features/Tools/EraserPresenter.swift",
        "struct EraserPresenter {\n    let failure: FastFormError?\n}\n",
    );
    write_source(
        root,
        "Features/Tools/SelectionPresenter.swift",
        "struct SelectionPresenter {\n    let failure: FastFormError?\n}\n",
    );
    write_source(
        root,
        "Features/Drawing/Platform/MetalCanvasView.swift",
        "import Shared.FFI\n\nstruct MetalCanvasView {\n    let bridge: FastForm?\n    let name = \"FastForm\"\n}\n",
    );

    // Scoped seeded violations.
    write_source(
        root,
        "Features/Inspector/InspectorStyle.swift",
        "struct InspectorStyle {\n    let form = FastForm()\n    let error = FastFormError.self\n    let calls = ff_doc_stroke_style\n    let style = FfStrokeStyle.self\n}\n",
    );
    write_source(
        root,
        "Features/Tools/ImportPresenter.swift",
        "struct ImportPresenter {\n    func load() { _ = ff_resource_add_begin }\n}\n",
    );
    write_source(
        root,
        "Features/Tools/ToolOptionsPresenter.swift",
        "struct ToolOptionsPresenter {\n    let params = FfToolParamsV2.self\n}\n",
    );
    write_source(
        root,
        "Features/Export/ExportFrameOverlay.swift",
        "struct ExportFrameOverlay {\n    let error: FastFormError?\n}\n",
    );
    write_source(
        root,
        "Shared/Contracts/Leak.swift",
        "import Shared.FFI\n\nstruct Leak {\n    let bridge: FastForm?\n}\n",
    );

    let violations = xtask::ios::arch_check(root);

    let inspector = violation_at(&violations, "Features/Inspector/InspectorStyle.swift");
    assert_eq!(inspector.rule, "ios-arch");
    for line in [2_u32, 3, 4, 5] {
        assert!(
            violations.iter().any(|violation| {
                violation
                    .path
                    .to_string_lossy()
                    .contains("InspectorStyle.swift")
                    && violation.line == line
            }),
            "scoped Inspector line {line} must be flagged: {violations:?}"
        );
    }
    assert!(
        points_at(&violations, "Features/Tools/ImportPresenter.swift"),
        "new ImportPresenter referencing ff_* must be flagged: {violations:?}"
    );
    assert!(
        points_at(&violations, "Features/Tools/ToolOptionsPresenter.swift"),
        "ToolOptionsPresenter referencing Ff* must be flagged: {violations:?}"
    );
    assert!(
        points_at(&violations, "Features/Export/ExportFrameOverlay.swift"),
        "ExportFrameOverlay referencing FastFormError must be flagged: {violations:?}"
    );
    let leak = violation_at(&violations, "Shared/Contracts/Leak.swift");
    assert_eq!(leak.line, 1, "Shared/Contracts may not import Shared/FFI");

    for allowed in [
        "Features/Export/ExportPresenter.swift",
        "Features/Inspector/InspectorPresenter.swift",
        "Shared/FFI/ExportDocumentSourceAdapter.swift",
        "Features/Library/LibraryPresenter.swift",
        "Features/Tools/BrushPanelPresenter.swift",
        "Features/Recovery/RecoveryPresenter.swift",
        "Features/Drawing/CanvasPresenter.swift",
        "Features/Tools/EraserPresenter.swift",
        "Features/Tools/SelectionPresenter.swift",
        "Features/Drawing/Platform/MetalCanvasView.swift",
    ] {
        assert!(
            !points_at(&violations, allowed),
            "`{allowed}` must stay clean: {violations:?}"
        );
    }

    // Seeding an FFI token into ExportPresenter turns it into a violation.
    write_source(
        root,
        "Features/Export/ExportPresenter.swift",
        "import Foundation\n\nstruct ExportPresenter {\n    let bridge = FastForm()\n}\n",
    );
    let seeded = xtask::ios::arch_check(root);
    assert!(
        points_at(&seeded, "Features/Export/ExportPresenter.swift"),
        "seeded FFI reference in ExportPresenter must be flagged: {seeded:?}"
    );
}
