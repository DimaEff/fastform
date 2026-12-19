import Foundation

#if canImport(UIKit)
import SwiftUI
import UIKit

/// Platform seam for sharing an exported file (`design/48 §2.7`).
struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]

    init(url: URL) {
        self.items = [url]
    }

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }

    func updateUIViewController(
        _ uiViewController: UIActivityViewController,
        context: Context
    ) {}
}
#else
/// Host-only stub of the share seam; the real UIKit sheet is compiled on iOS.
struct ShareSheet {
    let url: URL

    init(url: URL) {
        self.url = url
    }
}
#endif
