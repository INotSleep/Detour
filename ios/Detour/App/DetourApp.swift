import SwiftUI

@main
struct DetourApp: App {
    @StateObject private var app = AppModel()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environmentObject(app)
                .task { await app.start() }
                .onOpenURL { app.open(link: $0) }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active:
                app.resumed()
                PrivacyCover.hide()
            case .background:
                app.backgrounded()
                PrivacyCover.show()
            default:
                // The app switcher takes its picture now: hosts, terminals and secrets stay out of it.
                PrivacyCover.show()
            }
        }
    }
}

/// A plain screen over everything the app shows (sheets and the terminals included, which a view
/// in the hierarchy can't cover) while it is not in front.
@MainActor
enum PrivacyCover {
    private static var window: UIWindow?

    static func show() {
        guard window == nil, let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else { return }
        let w = UIWindow(windowScene: scene)
        w.windowLevel = .alert + 1
        w.rootViewController = UIHostingController(rootView: Cover())
        w.isHidden = false
        window = w
    }

    static func hide() {
        window?.isHidden = true
        window = nil
    }

    private struct Cover: View {
        var body: some View {
            ZStack {
                Color(uiColor: .systemBackground).ignoresSafeArea()
                Image(systemName: "lock.fill")
                    .font(.system(size: 36, weight: .semibold))
                    .foregroundStyle(.tint)
            }
        }
    }
}

struct RootView: View {
    @EnvironmentObject var app: AppModel
    @ObservedObject private var appearance = AppAppearance.shared

    var body: some View {
        Group {
            switch app.phase {
            case .loading: ProgressView()
            case .setup: LockView(setup: true)
            case .locked: LockView(setup: false)
            case .ready:
                MainView()
                    .fullScreenCover(isPresented: $app.showTerminals) {
                        TerminalsView()
                            .environmentObject(app)
                            .preferredColorScheme(appearance.scheme)
                            .tint(appearance.accent ?? Color.accentColor)
                    }
            }
        }
        .preferredColorScheme(appearance.scheme)
        .tint(appearance.accent ?? Color.accentColor)
        .alert("Unlock with \(Keychain.biometryName) next time?", isPresented: $app.offerBiometry) {
            Button("Use \(Keychain.biometryName)") { app.rememberWithBiometry(true) }
            Button("Not now", role: .cancel) { app.rememberWithBiometry(false) }
        }
    }
}
