import SwiftUI

/// Compact, in-popover keyboard source chooser. The list comes from public TIS
/// metadata and selecting an entry changes the real macOS input source.
struct InputSourcePicker: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme

    private var foreground: Color { scheme == .dark ? .white : .black }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 9) {
                Button(action: { store.back() }) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(foreground)
                        .frame(width: 24, height: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("返回")
                Text("输入法")
                    .font(.system(size: 15.5, weight: .semibold))
                    .foregroundStyle(foreground)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 18)
            .frame(height: 60)

            ForEach(store.inputSources) { source in
                Button(action: { store.selectInputMethod(source.id) }) {
                    HStack(spacing: 8) {
                        inputGlyph(source.glyph)
                        Text(source.name)
                            .font(.system(size: 14.5, weight: .medium))
                            .foregroundStyle(foreground)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        if store.inputMethodID == source.id {
                            Image(systemName: "checkmark")
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(Color.primary.opacity(0.42))
                        }
                    }
                    .padding(.horizontal, 12)
                    .frame(height: 27)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(source.name)
                .accessibilityValue(store.inputMethodID == source.id ? "当前输入法" : "")
            }

            Rectangle()
                .fill(Color.primary.opacity(0.10))
                .frame(height: 0.7)
                .padding(.horizontal, 12)
                .padding(.top, 3)

            Button(action: {
                store.openSystemSettings("com.apple.Keyboard-Settings.extension")
            }) {
                HStack {
                    Text("打开键盘设置")
                        .font(.system(size: 14.5, weight: .medium))
                        .foregroundStyle(foreground)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 12)
                .frame(height: 42)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("打开键盘设置")
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }

    private func inputGlyph(_ text: String) -> some View {
        ZStack {
            RoundedRectangle(cornerRadius: 5, style: .continuous)
                .fill(scheme == .dark ? Color.white.opacity(0.92) : Color.black)
                .frame(width: 20, height: 20)
            Text(text)
                .font(.system(size: text.count > 1 || text == "拼" ? 13 : 15.5,
                              weight: .heavy,
                              design: text == "A" ? .default : .rounded))
                .foregroundStyle(scheme == .dark ? Color.black : Color.white)
        }
    }
}
