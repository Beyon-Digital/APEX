import React, { useEffect, useRef } from 'react';
import Editor from '@monaco-editor/react';
import '../../lib/monacoSetup';
import { useThemeTick } from '../../lib/chartTheme';

interface Props {
  value: string;
  onChange: (value: string) => void;
  /** Ctrl/Cmd+S while the editor has focus. */
  onSave: () => void;
}

/** The Python editor, following the app's light or dark theme. */
export const CodeEditor: React.FC<Props> = ({ value, onChange, onSave }) => {
  useThemeTick(); // draws again when the theme changes
  const dark = document.documentElement.classList.contains('dark');
  const container = useRef<HTMLDivElement>(null);
  const save = useRef(onSave);
  useEffect(() => { save.current = onSave; }, [onSave]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's' && !event.repeat && event.target instanceof Node && container.current?.contains(event.target)) {
        event.preventDefault();
        event.stopPropagation();
        save.current();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);

  return (
    <div ref={container} className="min-h-48 flex-1" data-testid="strategy-editor">
      <Editor
        height="100%"
        language="python"
        theme={dark ? 'vs-dark' : 'vs'}
        value={value}
        onChange={(next) => { if (next !== undefined) onChange(next); }}
        options={{
          fontFamily: "'JetBrains Mono', 'Fira Code', monospace",
          fontSize: 13,
          lineHeight: 20,
          minimap: { enabled: false },
          scrollBeyondLastLine: false,
          padding: { top: 8 },
          renderLineHighlight: 'line',
          smoothScrolling: true,
          bracketPairColorization: { enabled: true },
          automaticLayout: true,
          tabSize: 4,
        }}
      />
    </div>
  );
};
