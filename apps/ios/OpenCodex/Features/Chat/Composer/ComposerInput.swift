import SwiftUI
import UIKit

/// A plain text editor that also accepts photos through the system edit menu and hardware ⌘V.
struct ComposerInput: UIViewRepresentable {
  let draft: Draft
  let controller: Controller
  @Binding var selection: NSRange?
  @Binding var focused: Bool
  @Binding var editMenuVisible: Bool
  let prompt: String
  let font: UIFont
  let onPaste: ([NSItemProvider]) -> Void

  @Environment(\.palette) private var palette
  @Environment(\.isEnabled) private var enabled

  /// Keep UIKit and the draft in sync at both ends of a send, without dismissing the keyboard.
  final class Controller {
    weak var editor: Editor?

    func capture(_ draft: Draft) -> Draft.Snapshot {
      // Otherwise the keyboard can retract a marked suffix while the request is in flight.
      if let editor, editor.input?.draft === draft, editor.markedTextRange != nil {
        editor.unmarkText()
        draft.text = editor.text
      }
      return draft.capture()
    }

    func acknowledge(_ snapshot: Draft.Snapshot, in draft: Draft) {
      guard draft.acknowledge(snapshot) else { return }
      guard let editor, let input = editor.input, input.draft === draft else { return }
      // A delegate callback can arrive before SwiftUI's next updateUIView. It must already
      // see the cleared text, even if the keyboard started marking the same text again.
      editor.input = nil
      if editor.markedTextRange != nil { editor.unmarkText() }
      editor.text = ""
      input.selection = nil
      editor.input = input
    }
  }

  func makeUIView(context: Context) -> Editor {
    let view = Editor()
    view.backgroundColor = .clear
    view.textContainer.lineFragmentPadding = 0
    view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    view.delegate = view
    view.accessibilityIdentifier = "composer.input"
    controller.editor = view
    return view
  }

  static func dismantleUIView(_ view: Editor, coordinator: ()) {
    view.input = nil
  }

  func updateUIView(_ view: Editor, context: Context) {
    // Don't publish delegate callbacks for changes coming from the draft itself.
    view.input = nil
    defer { view.input = self }
    if view.isEditable != enabled {
      view.isEditable = enabled
      view.isSelectable = enabled
    }
    view.accessibilityLabel = prompt
    if view.font != font || view.editingInsets != focused {
      view.font = font
      view.editingInsets = focused
      let inset = focused ? 6 : max(6, (44 - ceil(font.lineHeight)) / 2)
      view.textContainerInset = UIEdgeInsets(top: inset, left: 0, bottom: inset, right: 0)
    }
    view.textColor = palette.ui("text")
    view.tintColor = palette.ui("accent")
    let text = draft.text
    if view.markedTextRange == nil {
      if view.text != text { view.text = text }
      if let selection, selection != view.selectedRange, NSMaxRange(selection) <= text.utf16.count {
        view.selectedRange = selection
      }
    }
    if focused && enabled {
      if !view.isFirstResponder, view.window != nil { view.becomeFirstResponder() }
    } else if view.isFirstResponder {
      view.resignFirstResponder()
    }
  }

  func sizeThatFits(_ proposal: ProposedViewSize, uiView: Editor, context: Context) -> CGSize? {
    guard let width = proposal.width, width > 0 else { return nil }
    let size = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
    let inset = uiView.textContainerInset
    return CGSize(width: width, height: min(size.height, ceil(8 * font.lineHeight) + inset.top + inset.bottom))
  }

  final class Editor: UITextView, UITextViewDelegate {
    var input: ComposerInput?
    var editingInsets = false

    override func didMoveToWindow() {
      super.didMoveToWindow()
      if window != nil, isEditable, input?.focused == true { becomeFirstResponder() }
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
      if action == #selector(paste(_:)), isEditable, UIPasteboard.general.hasImages { return true }
      return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
      let board = UIPasteboard.general
      if isEditable, board.hasImages, let input {
        input.onPaste(board.itemProviders)
      } else {
        super.paste(sender)
      }
    }

    func textViewDidBeginEditing(_ textView: UITextView) { input?.focused = true }
    func textViewDidEndEditing(_ textView: UITextView) { input?.focused = false }

    func textView(_ textView: UITextView, willPresentEditMenuWith animator: UIEditMenuInteractionAnimating) {
      input?.editMenuVisible = true
    }

    func textView(_ textView: UITextView, willDismissEditMenuWith animator: UIEditMenuInteractionAnimating) {
      input?.editMenuVisible = false
    }

    func textViewDidChange(_ textView: UITextView) {
      input?.draft.text = text
      input?.selection = selectedRange
    }

    func textViewDidChangeSelection(_ textView: UITextView) {
      if isFirstResponder, input?.selection != selectedRange { input?.selection = selectedRange }
    }
  }
}
