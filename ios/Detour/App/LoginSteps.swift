import SwiftUI
import UIKit

/// What a server asks while a login to it goes on (a code), or that it waits (an approval in
/// another app).
struct LoginStep {
    struct Prompt {
        /// The prompt's last line: it names the field.
        let label: String
        /// The lines over it (a menu of ways to confirm).
        let above: String
        let echo: Bool
    }

    let id: Int
    let label: String
    let login: String
    let text: String
    let prompts: [Prompt]
    let again: Bool

    init?(_ data: [String: Any]) {
        guard let id = (data["id"] as? NSNumber)?.intValue else { return nil }
        self.id = id
        label = data["label"] as? String ?? ""
        login = "\(data["user"] as? String ?? "")@\(data["address"] as? String ?? "")"
        text = data["text"] as? String ?? ""
        again = data["again"] as? Bool ?? false
        prompts = (data["prompts"] as? [[String: Any]] ?? []).map { p in
            var lines = (p["text"] as? String ?? "").components(separatedBy: "\n")
            let last = lines.popLast() ?? ""
            return Prompt(label: last.trimmingCharacters(in: CharacterSet(charactersIn: " :：")), above: lines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines), echo: p["echo"] as? Bool ?? false)
        }
    }
}

/// Shows the steps of logins that go on (`login.step` and `login.over` of the core), one at a
/// time: an alert of the system's in a window of its own, over whatever the app shows. In the
/// app's window it would get in the way of what comes up there at the same moment: the terminals
/// open as the login starts, and SwiftUI drops a screen it can't present.
@MainActor
final class LoginSteps {
    static let shared = LoginSteps()

    private var steps: [LoginStep] = []
    private var alert: UIAlertController?
    private var window: UIWindow?
    /// The login the alert is for, and whether it only waits.
    private var shown: (id: Int, waits: Bool)?
    /// Logins something was typed in: what they wait for is the answer's check.
    private var typed: Set<Int> = []
    /// Between two alerts (the answer is on its way) the app under it can be used.
    private final class Window: UIWindow {
        override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
            rootViewController?.presentedViewController == nil ? nil : super.hitTest(point, with: event)
        }
    }

    /// Set by the app: nothing shows over the lock screen.
    var unlocked: () -> Bool = { true }

    func event(_ name: String, _ data: [String: Any]) {
        if name == "login.over" {
            guard let id = (data["id"] as? NSNumber)?.intValue else { return }
            steps.removeAll { $0.id == id }
            typed.remove(id)
            if shown?.id == id || steps.isEmpty { close { self.show() } }
            return
        }
        guard let step = LoginStep(data) else { return }
        if let i = steps.firstIndex(where: { $0.id == step.id }) { steps[i] = step } else { steps.append(step) }
        guard let first = steps.first, first.id == step.id else { return }
        // It still waits, and says something new.
        if let alert, let shown, shown.id == step.id, shown.waits, step.prompts.isEmpty, alert.presentingViewController != nil {
            alert.message = message(step)
            return
        }
        close { self.show() }
    }

    /// Shows the first step, unless it shows already; with none, or locked, nothing.
    func show() {
        guard let step = steps.first, unlocked() else { return hide() }
        if let alert, alert.presentingViewController != nil, !alert.isBeingDismissed { return }
        guard let root = host() else { return }
        // The last alert is still going away.
        guard root.presentedViewController == nil else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { self.show() }
            return
        }
        let a = make(step)
        alert = a
        shown = (step.id, step.prompts.isEmpty)
        root.present(a, animated: true)
    }

    /// The window's controller, with the app's look; nil while the app has no scene.
    private func host() -> UIViewController? {
        if let root = window?.rootViewController { return root }
        guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else { return nil }
        let w = Window(windowScene: scene)
        // Over the app, under the cover for the app switcher.
        w.windowLevel = .alert - 1
        let look = AppAppearance.shared
        w.overrideUserInterfaceStyle = look.scheme.map { $0 == .light ? UIUserInterfaceStyle.light : UIUserInterfaceStyle.dark } ?? .unspecified
        if let accent = look.accent { w.tintColor = UIColor(accent) }
        let root = UIViewController()
        root.view.backgroundColor = .clear
        w.rootViewController = root
        // The key window: the keyboard is for its field.
        w.makeKeyAndVisible()
        window = w
        return root
    }

    /// Takes the window away, and gives the keyboard back to the app.
    private func hide() {
        guard let w = window else { return }
        alert = nil
        shown = nil
        window = nil
        w.isHidden = true
        w.windowScene?.windows.first { $0.windowLevel == .normal }?.makeKey()
    }

    private func close(_ then: @escaping () -> Void) {
        let a = alert
        // Still coming up: UIKit takes no dismissal yet.
        if let a, a.isBeingPresented {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { self.close(then) }
            return
        }
        alert = nil
        shown = nil
        guard let a, a.presentingViewController != nil, !a.isBeingDismissed else { return then() }
        a.dismiss(animated: false, completion: then)
    }

    private func message(_ step: LoginStep) -> String {
        var parts = [step.login, step.text] + step.prompts.map(\.above)
        if step.prompts.isEmpty { parts.append(typed.contains(step.id) ? String(localized: "Checking…") : String(localized: "Approve the login in your authenticator app")) }
        if step.again { parts.append(String(localized: "Not accepted, try again")) }
        return parts.filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    private func make(_ step: LoginStep) -> UIAlertController {
        let a = UIAlertController(title: step.label, message: message(step), preferredStyle: .alert)
        a.addAction(UIAlertAction(title: String(localized: "Cancel"), style: .cancel) { [weak self] _ in self?.answer(step, nil) })
        guard !step.prompts.isEmpty else { return a }
        let connect = UIAlertAction(title: String(localized: "Connect"), style: .default) { [weak self, weak a] _ in
            self?.answer(step, (a?.textFields ?? []).map { $0.text ?? "" })
        }
        connect.isEnabled = false
        for p in step.prompts {
            a.addTextField { [weak a] field in
                field.placeholder = p.label
                field.isSecureTextEntry = !p.echo
                field.autocapitalizationType = .none
                field.autocorrectionType = .no
                field.spellCheckingType = .no
                // A code from a message is offered over the keyboard.
                let code = !p.label.localizedCaseInsensitiveContains("password")
                field.textContentType = code ? .oneTimeCode : .password
                // Codes are digits, as a rule: those first, letters a tap away.
                field.keyboardType = code ? .numbersAndPunctuation : .asciiCapable
                field.addAction(UIAction { _ in connect.isEnabled = (a?.textFields ?? []).contains { !($0.text ?? "").isEmpty } }, for: .editingChanged)
            }
        }
        a.addAction(connect)
        a.preferredAction = connect
        return a
    }

    /// What the person typed, one answer for each prompt; nil gives the login up. The alert closes
    /// itself; the core says what follows (another question, a wait, the end).
    private func answer(_ step: LoginStep, _ answers: [String]?) {
        if answers != nil { typed.insert(step.id) }
        Task { _ = try? await Core.shared.call("login_answer", ["id": step.id, "answers": answers]) }
    }
}
