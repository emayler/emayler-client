import { useEditor, type KeyboardShortcutCommand, Extension } from '@tiptap/react';
import { useEffect, useRef } from 'react';
import { shouldSeedEditorContent } from '@/lib/compose-editor-seed';
import { AutoComplete } from '@/components/create/editor-autocomplete';
import { defaultExtensions } from '@/components/create/extensions';
import Emoji, { gitHubEmojis } from '@tiptap/extension-emoji';
import { FileHandler } from '@tiptap/extension-file-handler';
import Placeholder from '@tiptap/extension-placeholder';
import { Plugin, PluginKey } from '@tiptap/pm/state';
import { TextSelection } from 'prosemirror-state';
import { Markdown } from 'tiptap-markdown';
import { cn } from '@/lib/utils';

const CustomModEnter = (onModEnter: KeyboardShortcutCommand) => {
  return Extension.create({
    name: 'handleModEnter',
    addKeyboardShortcuts: () => {
      return {
        'Mod-Enter': (props) => {
          return onModEnter(props);
        },
      };
    },
  });
};

const CustomModTab = (onTab: KeyboardShortcutCommand) => {
  return Extension.create({
    name: 'handleTab',
    addKeyboardShortcuts: () => {
      return {
        Tab: (props) => {
          return onTab(props);
        },
      };
    },
  });
};

const MouseDownSelection = Extension.create({
  name: 'mouseDownSelection',
  addProseMirrorPlugins: () => {
    return [
      new Plugin({
        key: new PluginKey('mouseDownSelection'),
        props: {
          handleDOMEvents: {
            mousedown: (view, event) => {
              const coords = view.posAtCoords({
                left: event.clientX,
                top: event.clientY,
              });

              if (coords) {
                const pos = coords.pos;
                const tr = view.state.tr;
                const selection = TextSelection.create(view.state.doc, pos);
                tr.setSelection(selection);
                view.dispatch(tr);
                view.focus();
              }

              return false;
            },
          },
        },
      }),
    ];
  },
});

const AutoCompleteExtension = ({
  sender,
  myInfo,
}: {
  sender?: {
    name?: string;
    email?: string;
  };
  myInfo?: {
    name?: string;
    email?: string;
  };
} = {}) => {
  return AutoComplete.configure({
    suggestions: {
      openers: [
        'Hi there,',
        'Hello,',
        'Dear',
        'Greetings,',
        'Good morning,',
        'Good afternoon,',
        'Good evening,',
      ],
      closers: ['Best regards,', 'Kind regards,', 'Sincerely,', 'Thanks,', 'Thank you,', 'Cheers,'],
      custom: [
        'I hope this email finds you well.',
        'I look forward to hearing from you.',
        'Please let me know if you have any questions.',
      ],
    },
    sender,
    myInfo,
  });
};

const useComposeEditor = ({
  initialValue,
  isReadOnly,
  placeholder,
  onChange,
  onLengthChange,
  onBlur,
  onFocus,
  onKeydown,
  onMousedown,
  onModEnter,
  onTab,
  myInfo,
  sender,
  autofocus = false,
}: {
  initialValue?: Record<string, unknown> | string | null;
  isReadOnly?: boolean;
  placeholder?: string;
  // Events
  onChange?: (content: Record<string, unknown>) => void | Promise<void>;
  onAttachmentsChange?: (attachments: File[]) => void | Promise<void>;
  onLengthChange?: (length: number) => void | Promise<void>;
  onBlur?: NonNullable<Parameters<typeof useEditor>[0]>['onBlur'];
  onFocus?: NonNullable<Parameters<typeof useEditor>[0]>['onFocus'];
  onKeydown?: (event: KeyboardEvent) => void | Promise<void>;
  onMousedown?: (event: MouseEvent) => void | Promise<void>;
  // Keyboard Shortcuts
  onModEnter?: KeyboardShortcutCommand;
  onTab?: KeyboardShortcutCommand;
  // State Information
  myInfo?: {
    name?: string;
    email?: string;
  };
  sender?: {
    name?: string;
    email?: string;
  };
  autofocus?: boolean;
}) => {
  const extensions = [
    ...defaultExtensions,
    Markdown,
    FileHandler.configure({
      allowedMimeTypes: ['image/png', 'image/jpeg', 'image/gif', 'image/webp'],
      onDrop: (currentEditor, files, pos) => {
        files.forEach((file) => {
          const fileReader = new FileReader();

          fileReader.readAsDataURL(file);
          fileReader.onload = () => {
            currentEditor
              .chain()
              .insertContentAt(pos, {
                type: 'image',
                attrs: {
                  src: fileReader.result,
                },
              })
              .focus()
              .run();
          };
        });
      },
      onPaste: (currentEditor, files, htmlContent) => {
        files.forEach((file) => {
          if (htmlContent) {
            return false;
          }

          const fileReader = new FileReader();

          fileReader.readAsDataURL(file);
          fileReader.onload = () => {
            currentEditor
              .chain()
              .insertContentAt(currentEditor.state.selection.anchor, {
                type: 'image',
                attrs: {
                  src: fileReader.result,
                },
              })
              .focus()
              .run();
          };
        });
      },
    }),
    AutoCompleteExtension({
      myInfo,
      sender,
    }),
    ...(onModEnter
      ? [
          CustomModEnter((props) => {
            return onModEnter(props);
          }),
        ]
      : []),
    ...(onTab
      ? [
          CustomModTab((props) => {
            return onTab(props);
          }),
        ]
      : []),
    ...(isReadOnly ? [] : [MouseDownSelection]),
    Placeholder.configure({
      placeholder,
    }),
    Emoji.configure({
      emojis: gitHubEmojis,
      enableEmoticons: true,
      // suggestion,
    }),
    // breaks the image upload
    // ...(onAttachmentsChange
    //   ? [
    //       PreventNavigateOnDragOver((files) => {
    //         onAttachmentsChange(files);
    //       }),
    //     ]
    //   : []),
  ];

  const editor = useEditor({
    editable: !isReadOnly,
    autofocus: autofocus ? 'end' : false,
    onCreate: ({ editor }) => {
      //   if (onLengthChange) {
      //     const content = editor.getText();
      //     void onLengthChange(content.length);
      //   }
      if (autofocus) {
        setTimeout(() => {
          editor.commands.focus('end');
        }, 100);
      }
    },
    onUpdate: ({ editor }) => {
      if (onChange) {
        void onChange(editor.getJSON());
      }

      if (onLengthChange) {
        const content = editor.getText();
        void onLengthChange(content.length);
      }
    },
    // Always create the editor empty, exactly like a fresh compose.
    // Restored draft content is seeded after mount (below): creating
    // the editor with content was the one structural difference
    // between a reopened draft and a fresh compose, and reopened
    // drafts came up non-typeable (selection worked, insertion and
    // paste did not — ProseMirror's editable=false signature).
    content: undefined,
    immediatelyRender: true,
    shouldRerenderOnTransaction: false,
    extensions,
    // Re-assert editability on focus: Tiptap's option sync preserves
    // `editable: editor.isEditable` on re-render, so a single
    // transient non-editable moment could otherwise stick forever.
    onFocus: (props) => {
      if (isReadOnly) return;
      props.editor.setEditable(true, false);
      onFocus?.(props);
    },
    onBlur: isReadOnly ? undefined : onBlur,
    editorProps: {
      attributes: {
        class: cn(
          'prose dark:prose-invert prose-headings:font-title focus:outline-none max-w-full',
          isReadOnly && 'pointer-events-none select-text',
        ),
      },
      handleDOMEvents: {
        mousedown: (_, event) => {
          if (onMousedown && !isReadOnly) {
            void onMousedown(event);
          }

          return false;
        },
        keydown: (_, event) => {
          if (onKeydown && !isReadOnly) {
            void onKeydown(event);
          }

          return false;
        },
      },
    },
  });

  // Seed the content that was present at mount (a reopened draft)
  // into the freshly created, empty editor — the same state a fresh
  // compose starts from. Only the mount-time value is seeded here;
  // content arriving later is handled by the caller's seeding effect.
  // emitUpdate=false so seeding never marks the composer dirty.
  const mountValueRef = useRef(initialValue);
  const seededForEditorRef = useRef<{ editor: typeof editor; value: unknown } | null>(null);
  useEffect(() => {
    if (!editor) return;
    if (seededForEditorRef.current?.editor === editor) return;
    seededForEditorRef.current = { editor, value: mountValueRef.current };
    const value = mountValueRef.current;
    if (!value) return;
    const seededKey = typeof value === 'string' ? value : JSON.stringify(value);
    if (!shouldSeedEditorContent(null, seededKey, editor.getText())) return;
    editor.commands.setContent(value as never, false);
    if (!isReadOnly) editor.setEditable(true, false);
  }, [editor, isReadOnly]);

  // useEditor only applies `editable` at creation; a reopened draft
  // whose composer mounted while a send/AI operation held isLoading
  // could stay non-editable after it cleared (native3). Re-assert the
  // editable flag whenever the read-only state changes, and heal it
  // after any render that left it flipped off (Tiptap's option sync
  // preserves `editable: editor.isEditable`, which can stick false).
  // emitUpdate=false: toggling editability is not a content change,
  // and the emitted update used to mark untouched drafts dirty.
  useEffect(() => {
    editor?.setEditable(!isReadOnly, false);
  }, [editor, isReadOnly]);

  useEffect(() => {
    if (editor && !isReadOnly && !editor.isEditable) {
      editor.setEditable(true, false);
    }
  });

  return editor;
};

export default useComposeEditor;
