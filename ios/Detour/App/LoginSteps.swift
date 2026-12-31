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
/// time. An alert of the system's: it comes over whatever the app shows, sheets and the
/// terminals included.
@MainActor
final class LoginSteps {
    static let shared = LoginSteps()

    private var steps: [LoginStep] = []
    private var alert: UIAlertController?
    /// The login the alert is for, and whether it only waits.
    private var shown: (id: Int, waits: Bool)?
    /// Logins something was typed in: what they wait for is the answer's check.
    private var typed: Set<Int> = []
    /// Set by the app: nothing shows over the lock screen.
    var unlocked: () -> Bool = { true }

    func event(_ name: String, _ data: [String: Any]) {
        if name == "login.over" {
            guard let id = (data["id"] as? NSNumber)?.intValue else { return }
            steps.removeAll { $0.id == id }
            typed.remove(id)
            if shown?.id == id { close { self.show() } }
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

    /// Shows the first step, unless it shows already (the app came back, or was unlocked).
    func show() {
        guard let step = steps.first, unlocked() else { return }
        if let alert, alert.presentingViewController != nil, !alert.isBeingDismissed { return }
        // Something is coming up or going away (the terminals, a sheet): over it once it is there.
        guard let top = top(), top.view.window != nil, !top.isBeingPresented, !top.isBeingDismissed, top.transitionCoordinator == nil else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { self.show() }
            return
        }
        let a = make(step)
        alert = a
        shown = (step.id, step.prompts.isEmpty)
        top.present(a, animated: true)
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
                field.textContentType = p.label.localizedCaseInsensitiveContains("password") ? .password : .oneTimeCode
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

    /// The controller on top of the app's own window (not of the cover for the app switcher).
    private func top() -> UIViewController? {
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        var c = windows.first { $0.windowLevel == .normal && $0.isKeyWindow }?.rootViewController ?? windows.first { $0.windowLevel == .normal }?.rootViewController
        while let next = c?.presentedViewController { c = next }
        return c
    }
}
