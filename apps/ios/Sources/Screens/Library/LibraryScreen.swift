import SwiftUI
import UIKit

/// The library overlay (`design/48 §2.6`, `§2.8`): 320 pt overlay in regular
/// width, full-screen in compact. Renders boards with thumbnails, New/Open
/// (external `.fastform` copied into the library), context Rename/Duplicate/
/// Delete with confirmation and localized open-error dialogs.
struct LibraryScreen: View {
    @StateObject private var presenter: LibraryPresenter
    @State private var showsPicker = false
    @State private var renameTarget: DocumentMeta?
    @State private var renameText = ""

    let locale: UiLocale
    let onOpen: (OpenedDocument) -> Void
    let onClose: () -> Void

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass

    init(
        root: URL = LibraryPaths.defaultRoot(),
        locale: UiLocale,
        onOpen: @escaping (OpenedDocument) -> Void,
        onClose: @escaping () -> Void
    ) {
        _presenter = StateObject(wrappedValue: LibraryPresenter(root: root))
        self.locale = locale
        self.onOpen = onOpen
        self.onClose = onClose
    }

    private func text(_ key: I18nKey) -> String {
        Strings.text(key, locale: locale)
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            content
        }
        .frame(
            minWidth: horizontalSizeClass == .compact ? nil : 320,
            maxWidth: horizontalSizeClass == .compact ? .infinity : 320,
            maxHeight: .infinity,
            alignment: .top
        )
        .background(.regularMaterial)
        .sheet(isPresented: $showsPicker) {
            DocumentPicker { url in
                showsPicker = false
                guard let url,
                      let opened = presenter.openExternal(url: url)
                else {
                    return
                }
                onOpen(opened)
                onClose()
            }
        }
        .alert(
            text("library.rename"),
            isPresented: Binding(
                get: { renameTarget != nil },
                set: { if !$0 { renameTarget = nil } }
            )
        ) {
            TextField(text("library.title"), text: $renameText)
            Button(text("confirm.cancel"), role: .cancel) {
                renameTarget = nil
            }
            Button(text("confirm.accept")) {
                if let meta = renameTarget {
                    _ = presenter.rename(meta, to: renameText)
                }
                renameTarget = nil
            }
        }
        .alert(
            text("library.delete.confirm"),
            isPresented: Binding(
                get: { presenter.pendingDelete != nil },
                set: { if !$0 { presenter.cancelDelete() } }
            )
        ) {
            Button(text("confirm.cancel"), role: .cancel) {
                presenter.cancelDelete()
            }
            Button(text("library.delete"), role: .destructive) {
                _ = presenter.confirmDelete()
            }
        }
        .alert(
            presenter.lastErrorKey.map(text) ?? text("library.title"),
            isPresented: Binding(
                get: { presenter.pendingDialog == .error },
                set: { if !$0 { presenter.dismissDialog() } }
            )
        ) {
            Button(text("confirm.accept")) {
                presenter.dismissDialog()
            }
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            Button(text("library.done")) {
                onClose()
            }
            .accessibilityIdentifier("library.done")
            Text(text("library.title"))
                .font(.headline)
            Spacer()
            Button {
                showsPicker = true
            } label: {
                Label(text("library.open"), systemImage: "folder")
            }
            .accessibilityIdentifier("library.open")
            Button {
                if let opened = try? presenter.newDocument() {
                    onOpen(opened)
                    onClose()
                }
            } label: {
                Label(text("library.new"), systemImage: "plus")
            }
            .accessibilityIdentifier("library.new")
        }
        .padding(12)
    }

    @ViewBuilder
    private var content: some View {
        if presenter.items.isEmpty {
            VStack(spacing: 12) {
                Text(text("library.empty"))
                    .foregroundStyle(.secondary)
                Button(text("library.new")) {
                    if let opened = try? presenter.newDocument() {
                        onOpen(opened)
                        onClose()
                    }
                }
                .buttonStyle(.borderedProminent)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollView {
                LazyVGrid(
                    columns: [GridItem(.adaptive(minimum: 140), spacing: 12)],
                    spacing: 12
                ) {
                    ForEach(presenter.items, id: \.id) { meta in
                        itemCard(meta)
                    }
                }
                .padding(12)
            }
        }
    }

    private func itemCard(_ meta: DocumentMeta) -> some View {
        VStack(spacing: 6) {
            Button {
                if let opened = presenter.openLibraryDocument(meta) {
                    onOpen(opened)
                    onClose()
                }
            } label: {
                thumbnailView(for: meta)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("library.document.\(meta.id.rawValue)")
            Text(meta.displayName)
                .font(.callout)
                .lineLimit(1)
        }
        .padding(8)
        .background(
            UiTokens.Color.surface,
            in: RoundedRectangle(cornerRadius: UiTokens.Radius.m)
        )
        .contextMenu {
            Button(text("library.rename")) {
                renameText = meta.displayName
                renameTarget = meta
            }
            Button(text("library.duplicate")) {
                _ = presenter.duplicate(meta)
            }
            Button(text("library.delete"), role: .destructive) {
                presenter.requestDelete(meta)
            }
        }
    }

    @ViewBuilder
    private func thumbnailView(for meta: DocumentMeta) -> some View {
        if let url = presenter.thumbnailURL(for: meta),
           let image = UIImage(contentsOfFile: url.path) {
            Image(uiImage: image)
                .resizable()
                .scaledToFit()
                .frame(height: 96)
        } else {
            RoundedRectangle(cornerRadius: UiTokens.Radius.s)
                .fill(UiTokens.Color.surface)
                .frame(height: 96)
                .overlay {
                    Image(systemName: "square.on.square")
                        .foregroundStyle(.secondary)
                }
        }
    }
}
