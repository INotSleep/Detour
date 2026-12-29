import SwiftUI

enum HostTags {
    static func key(_ tag: String) -> String {
        tag.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    static func parse(_ text: String) -> [String] {
        var seen = Set<String>()
        return text.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && seen.insert(key($0)).inserted }
    }
}

/// Suggest existing host tags only while the person types a new one.
struct HostTagField: View {
    let placeholder: LocalizedStringKey
    @Binding var text: String
    var vault: String? = nil
    @EnvironmentObject private var app: AppModel
    @FocusState private var focused: Bool
    @State private var editing = 0
    @State private var suggestions: [String] = []

    var body: some View {
        TextField(placeholder, text: $text)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .focused($focused)
            .onChange(of: text) { old, value in
                guard focused else { return }
                // iOS 17 doesn't expose the caret. Find the changed tag by the unchanged suffix.
                let suffix = zip(old.reversed(), value.reversed()).prefix { $0.0 == $0.1 }.count
                let index = value.dropLast(suffix).filter { $0 == "," }.count
                let parts = value.components(separatedBy: ",")
                editing = index
                suggestions = matches(HostTags.key(parts[index]))
            }
            .onChange(of: focused) { _, active in
                if !active { suggestions = [] }
            }
        if focused {
            ForEach(suggestions, id: \.self) { tag in
                Button {
                    var parts = text.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
                    guard parts.indices.contains(editing) else { return }
                    parts[editing] = tag
                    text = parts.joined(separator: ", ") + (editing == parts.count - 1 ? ", " : "")
                    suggestions = []
                    focused = true
                } label: {
                    Label(tag, systemImage: "tag").lineLimit(1)
                }
            }
        }
    }

    private func matches(_ query: String) -> [String] {
        guard !query.isEmpty else { return [] }
        var seen = Set(HostTags.parse(text).map(HostTags.key))
        var found: [String] = []
        for v in app.vaults where vault == nil || vault == v.id {
            for host in v.hosts {
                for tag in host.tags ?? [] {
                    let key = HostTags.key(tag)
                    if key.contains(query), seen.insert(key).inserted {
                        found.append(tag.trimmingCharacters(in: .whitespacesAndNewlines))
                        if found.count == 5 { return found }
                    }
                }
            }
        }
        return found
    }
}
