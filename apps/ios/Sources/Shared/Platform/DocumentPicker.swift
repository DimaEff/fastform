import Foundation

#if canImport(UIKit)
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Platform seam for picking an external `.fastform` file (`design/48 §2.6`).
///
/// M4 copies the picked file into the library (`LibraryPresenter.openExternal`);
/// open-in-place is M5. The UIKit controller stays in `Shared/Platform`.
struct DocumentPicker: UIViewControllerRepresentable {
    static let fileExtension = "fastform"

    let onPick: (URL?) -> Void

    init(onPick: @escaping (URL?) -> Void) {
        self.onPick = onPick
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(onPick: onPick)
    }

    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let type = UTType(filenameExtension: Self.fileExtension) ?? .data
        let controller = UIDocumentPickerViewController(
            forOpeningContentTypes: [type],
            asCopy: true
        )
        controller.delegate = context.coordinator
        controller.allowsMultipleSelection = false
        return controller
    }

    func updateUIViewController(
        _ uiViewController: UIDocumentPickerViewController,
        context: Context
    ) {}

    final class Coordinator: NSObject, UIDocumentPickerDelegate {
        let onPick: (URL?) -> Void

        init(onPick: @escaping (URL?) -> Void) {
            self.onPick = onPick
        }

        func documentPicker(
            _ controller: UIDocumentPickerViewController,
            didPickDocumentsAt urls: [URL]
        ) {
            onPick(urls.first)
        }

        func documentPickerWasCancelled(
            _ controller: UIDocumentPickerViewController
        ) {
            onPick(nil)
        }
    }
}
#else
/// Host-only stub of the picker seam; the real UIKit picker is compiled on
/// iOS only.
struct DocumentPicker {
    static let fileExtension = "fastform"

    let onPick: (URL?) -> Void

    init(onPick: @escaping (URL?) -> Void) {
        self.onPick = onPick
    }
}
#endif
