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

#if canImport(UIKit)
/// Production `DocumentPickerPresenting` over the system image picker
/// (`design/50 §8.4`). It presents `UIDocumentPickerViewController` for
/// `.image` content and returns a security-scoped URL; the normalizer wraps
/// access in `startAccessingSecurityScopedResource`/`stop`.
final class SystemDocumentPickerPresenter: NSObject, DocumentPickerPresenting, UIDocumentPickerDelegate {
    private var continuation: CheckedContinuation<URL, Error>?

    @MainActor
    func pickImage() async throws -> URL {
        guard continuation == nil else {
            throw ImageImportError.cancelled
        }
        guard let presenter = Self.topViewController() else {
            throw ImageImportError.cancelled
        }
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            let controller = UIDocumentPickerViewController(
                forOpeningContentTypes: [.image],
                asCopy: false
            )
            controller.delegate = self
            controller.allowsMultipleSelection = false
            presenter.present(controller, animated: true)
        }
    }

    func documentPicker(
        _ controller: UIDocumentPickerViewController,
        didPickDocumentsAt urls: [URL]
    ) {
        finish(with: urls.first)
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        finish(with: nil)
    }

    private func finish(with url: URL?) {
        guard let continuation else { return }
        self.continuation = nil
        if let url {
            continuation.resume(returning: url)
        } else {
            continuation.resume(throwing: ImageImportError.cancelled)
        }
    }

    @MainActor
    private static func topViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let windows = scenes.flatMap(\.windows)
        let root = windows.first(where: \.isKeyWindow)?.rootViewController
            ?? windows.first?.rootViewController
        var controller = root
        while let presented = controller?.presentedViewController {
            controller = presented
        }
        return controller
    }
}
#else
/// Host-only adapter for the image picker; the real UIKit picker is compiled
/// on iOS only.
final class SystemDocumentPickerPresenter: DocumentPickerPresenting {
    func pickImage() async throws -> URL {
        throw ImageImportError.cancelled
    }
}
#endif
