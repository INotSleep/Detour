import SwiftUI

/// Sync for this phone: connects it to the vault the person already syncs (with a code from
/// another device, or the recovery key), or turns sync on with this phone's vault.
struct SyncJoinView: View {
    enum Mode: String, Identifiable {
        case connect, create
        var id: String { rawValue }
    }

    @EnvironmentObject var app: AppModel
    @Environment(\.dismiss) private var dismiss
    @StateObject private var storage = StorageModel()
    @State var mode: Mode = .connect
    @State private var code = ""
    @State private var scanning = false
    @State private var busy = false
    @State private var error: String?
    /// Turning on found the person's vault there already.
    @State private var found = false
    /// Turned on: the recovery key to keep.
    @State private var recovery = false
    /// The repository or drive folder came from a link: where it leads is confirmed before connecting.
    @State private var fromLink = false
    @State private var confirmPlace = false
    /// The vault is someone's other than this phone's: its own hosts and keys go there only if the person says so.
    @State private var askMerge = false
    /// The repository's server is new: its key, to trust before going on.
    @State private var newServerKey: String?
    @State private var trusted: String?

    var body: some View {
        NavigationStack {
            Group {
                if recovery {
                    RecoveryKeyView()
                        .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
                } else {
                    form
                }
            }
            .navigationTitle(recovery ? String(localized: "Recovery key") : mode == .create ? String(localized: "Turn on sync") : String(localized: "Connect to your vault"))
            .navigationBarTitleDisplayMode(.inline)
        }
        .interactiveDismissDisabled(recovery)
    }

    private var form: some View {
        Form {
            StorageSections(model: storage)
            if mode == .connect {
                Section {
                    HStack {
                        TextField("XXXX-XXXX-XXXX-XXXX", text: $code)
                            .textInputAutocapitalization(.characters)
                            .autocorrectionDisabled()
                            .font(.body.monospaced())
                        if JoinScanSheet.supported {
                            Button { scanning = true } label: { Image(systemName: "qrcode.viewfinder").font(.title3) }
                                .buttonStyle(.borderless)
                                .accessibilityLabel("Scan the code")
                        }
                    }
                } header: {
                    Text("Code from another device or recovery key")
                } footer: {
                    if found { Text(storage.kind == .drive ? "This folder already has your vault" : "This repository already has your vault") }
                }
            }
            if let error {
                Text(error).foregroundStyle(.red).font(.footnote)
            }
        }
        .toolbar {
            ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            ToolbarItem(placement: .confirmationAction) {
                if busy {
                    ProgressView()
                } else {
                    Button(mode == .create ? String(localized: "Turn on") : String(localized: "Connect")) { Task { await submit() } }.disabled(!ready)
                }
            }
        }
        .sheet(isPresented: $scanning) { JoinScanSheet { apply($0) } }
        .alert(String(localized: "Sync this device's vault with \(placeName)?"), isPresented: $confirmPlace) {
            Button("Cancel", role: .cancel) {}
            Button("Connect") { Task { await submit(placeConfirmed: true) } }
        }
        .alert("Add this device's hosts and keys to the synced vault?", isPresented: $askMerge) {
            Button("Cancel", role: .cancel) {}
            Button("Add and connect") { Task { await submit(placeConfirmed: true, merge: true) } }
        }
        .newServerKeyAlert($newServerKey) { fp in Task { await submit(placeConfirmed: true, trust: fp) } }
        .onAppear { apply(app.pendingJoin) }
        .onChange(of: app.pendingJoin) { _, link in apply(link) }
        .onChange(of: storage.kind) { error = nil; found = false }
        .onChange(of: storage.url) { trusted = nil }
    }

    /// Fills the form from the other device's QR.
    private func apply(_ link: JoinLink?) {
        guard let link else { return }
        mode = .connect
        code = link.code
        if let repo = link.repo {
            storage.url = repo
            storage.kind = .git
            fromLink = true
        }
        if let drive = link.drive {
            storage.kind = .drive
            storage.provider = drive.provider
            storage.folder = drive
            storage.driveAccount = drive.account
            fromLink = true
        }
        app.pendingJoin = nil
    }

    /// Where the vault would sync: the repository's server and path, or the drive and its folder.
    private var placeName: String {
        if storage.kind == .drive { return "\(storage.provider.name): \(storage.folder?.title ?? "")" }
        let url = storage.trimmedURL
        return URLComponents(string: url).flatMap { c in c.host.map { $0 + c.path } } ?? url
    }

    private var ready: Bool {
        storage.ready && (mode == .create || !code.trimmingCharacters(in: .whitespaces).isEmpty)
    }

    private func submit(placeConfirmed: Bool = false, merge: Bool = false, trust: String? = nil) async {
        if let trust { trusted = trust }
        // A link chose where this phone's vault goes: the person sees where first.
        if mode == .connect && fromLink && !placeConfirmed {
            confirmPlace = true
            return
        }
        busy = true
        error = nil
        defer { busy = false }
        let code = code.trimmingCharacters(in: .whitespaces)
        do {
            switch (mode, storage.kind) {
            case (.connect, .drive):
                _ = try await Core.shared.call("sync_join_drive", ["drive": storage.drive, "code": code, "merge": merge])
            case (.connect, .git):
                var params = storage.git
                params["code"] = code
                params["merge"] = merge
                if let trusted { params["trustFingerprint"] = trusted }
                _ = try await Core.shared.call("sync_join_git", params)
            case (.create, .drive):
                _ = try await Core.shared.call("sync_enable_drive", ["drive": storage.drive])
            case (.create, .git):
                var params = storage.git
                if let trusted { params["trustFingerprint"] = trusted }
                _ = try await Core.shared.call("sync_enable_git", params)
            }
            await app.reload()
            if mode == .create { recovery = true } else { dismiss() }
        } catch let f as CoreFailure where f.kind == "hostKeyUnknown" && f["fingerprint"] != nil {
            newServerKey = f["fingerprint"]
        } catch let f as CoreFailure where f.kind == "syncHasRecords" {
            askMerge = true
        } catch let f as CoreFailure where f.kind == "syncExists" {
            // The person's vault is there already: this phone joins it.
            mode = .connect
            found = true
        } catch {
            self.error = coreErrorText(error, folder: storage.kind == .drive)
        }
    }
}

extension View {
    /// Asks whether to trust the key of a repository's server seen for the first time.
    func newServerKeyAlert(_ fingerprint: Binding<String?>, trust: @escaping (String) -> Void) -> some View {
        alert("New server key", isPresented: Binding(get: { fingerprint.wrappedValue != nil }, set: { if !$0 { fingerprint.wrappedValue = nil } }), presenting: fingerprint.wrappedValue) { fp in
            Button("Cancel", role: .cancel) {}
            Button("Trust and connect") { trust(fp) }
        } message: { fp in
            Text(fp)
        }
    }
}

/// The recovery key of the synced vault: the way back in without another device.
struct RecoveryKeyView: View {
    @State private var key = ""
    @State private var copies = 0

    var body: some View {
        Form {
            Section {
                Text(key.isEmpty ? "…" : key)
                    .font(.callout.monospaced())
                    .textSelection(.enabled)
            }
            Section {
                Button {
                    SecretClipboard.copy(key)
                    Haptics.success()
                    copies += 1
                } label: {
                    Label(copies > 0 ? String(localized: "Copied") : String(localized: "Copy"), systemImage: copies > 0 ? "checkmark" : "doc.on.doc")
                }
                .disabled(key.isEmpty)
                .sensoryFeedback(.success, trigger: copies)
                if !key.isEmpty {
                    ShareLink(item: key) { Label("Save or send", systemImage: "square.and.arrow.up") }
                }
            }
        }
        .task { key = (try? await Core.shared.call("sync_recovery_key") as? String) ?? "" }
    }
}
