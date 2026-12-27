import SwiftUI

/// Tags as text ("prod, api"), and those the vault has already to add or take off with a tap.
struct TagsField: View {
    let placeholder: LocalizedStringKey
    @Binding var text: String
    let known: [String]

    var body: some View {
        TextField(placeholder, text: $text)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
        if !known.isEmpty {
            let picked = Tags.parse(text)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(known, id: \.self) { tag in
                        let on = Tags.has(picked, tag)
                        Button {
                            Haptics.tap()
                            text = (on ? picked.filter { !Tags.has([$0], tag) } : picked + [tag]).joined(separator: ", ")
                        } label: {
                            Text(verbatim: tag)
                                .font(.subheadline)
                                .lineLimit(1)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 6)
                                .background(on ? Color.accentColor : Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 8))
                                .foregroundStyle(on ? Color.white : Color.primary)
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(on ? .isSelected : [])
                    }
                }
            }
        }
    }
}
