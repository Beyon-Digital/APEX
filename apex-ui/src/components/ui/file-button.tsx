import React, { useRef } from 'react';
import { Button, type ButtonProps } from './button';

type FileButtonProps = Omit<ButtonProps, 'onClick'> & {
  /** Extensions or types offered by the system's file chooser. */
  accept: string;
  onFile: (file: File) => void;
  inputTestId?: string;
};

/** A button that opens the system's file chooser. The same file can be chosen again. */
export const FileButton: React.FC<FileButtonProps> = ({ accept, onFile, inputTestId, children, ...props }) => {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <Button {...props} onClick={() => input.current?.click()}>{children}</Button>
      <input
        ref={input}
        type="file"
        accept={accept}
        hidden
        data-testid={inputTestId}
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = '';
          if (file) onFile(file);
        }}
      />
    </>
  );
};
